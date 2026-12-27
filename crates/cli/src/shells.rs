//! `yi tui`, `yi console` and `yi serve` launchers, their shared drive-script loader, and the
//! daemon socket they resolve. Lifted out of main.rs, which the console landing pushed past 1200.

use crate::Args;

pub(crate) mod hosts;
#[cfg(feature = "tui")]
use crate::{
    Resume, attach_store, build_session, config, default_session_dir, effective_cwd, exit_refused,
    release_lane, session_target,
};

#[cfg(feature = "tui")]
pub fn run_tui_command(args: &Args, initial_prompt: Option<String>) -> i32 {
    use std::io::IsTerminal;
    if !args.headless && !std::io::stdin().is_terminal() {
        eprintln!("error: yi tui needs a terminal (use `yi ask` when piping)");
        return 2;
    }
    let runtime = match crate::current_thread() {
        Ok(runtime) => runtime,
        Err(code) => return code,
    };
    let (ask_tx, ask_rx) = std::sync::mpsc::channel::<yi_tui::AskRequest>();
    let asker: yi_runtime::Asker =
        std::sync::Arc::new(move |ask: &yi_runtime::PermissionAsk<'_>| {
            let (reply_tx, reply_rx) = std::sync::mpsc::channel();
            let request = yi_tui::AskRequest {
                title: ask.title.to_owned(),
                description: ask.text(),
                grants: ask.grants.iter().map(|grant| grant.label.clone()).collect(),
                reply: reply_tx,
                tool_call_id: ask.tool_call_id.map(str::to_owned),
            };
            if ask_tx.send(request).is_err() {
                return yi_runtime::AskOutcome::Reject;
            }
            match reply_rx.recv() {
                Ok(yi_tui::AskChoice::AllowOnce) => yi_runtime::AskOutcome::AllowOnce,
                Ok(yi_tui::AskChoice::AllowAlways(index)) => {
                    yi_runtime::AskOutcome::AllowAlways(index)
                }
                _ => yi_runtime::AskOutcome::Reject,
            }
        });
    let target = session_target(args);
    let (session, host) = {
        let _guard = runtime.enter();
        match build_session(args, Some(asker), None, Some(&target.id), true, [false; 2]) {
            Ok(built) => built,
            Err(refused) => return exit_refused(refused),
        }
    };
    let session_name = match attach_store(args, &session, &target) {
        Ok(id) => id,
        Err(error) if args.resume == Resume::Fresh => {
            eprintln!("warning: session store unavailable: {error}");
            "yi".to_owned()
        }
        Err(error) => {
            eprintln!("error: {error}");
            return 1;
        }
    };
    let model = session.model();
    let work = crate::work_dir(session.lane().and_then(|lane| lane.path()), args);
    let lane = session
        .lane()
        .and_then(|lane| lane.row())
        .map(|(_, row)| row);
    let options = yi_tui::TuiOptions {
        model: model.clone(),
        session_name: session_name.clone(),
        cwd: work.display().to_string(),
        lane,
        context_window: model.context_window,
        session_dir: default_session_dir(args).display().to_string(),
        keys: configured_keys(),
        initial_prompt,
        pace: reveal_pace(args),
        follow: configured_follow(),
        subagent_linger: configured_subagent_linger(),
        assist: native_assist(args),
        start_notice: crate::user_config::start_notice(args.headless),
    };
    let control = match control(args) {
        Ok(control) => control,
        Err(code) => return code,
    };
    if args.headless {
        let script = match load_drive_script(&args.keys, yi_tui::parse_script) {
            Ok(script) => script,
            Err(code) => return code,
        };
        let common = drive_common(args);
        let drive = yi_tui::DriveOptions {
            script,
            frames_dir: common.frames_dir,
            record: common.record,
            snap: args.snap.clone().map(std::path::PathBuf::from),
            deadline_secs: common.deadline_secs,
            width: common.width,
            height: common.height,
            theme: config().theme.clone(),
        };
        let session = std::sync::Arc::new(session);
        let code = yi_tui::run_headless(
            runtime,
            std::sync::Arc::clone(&session),
            host,
            ask_rx,
            options,
            drive,
        );
        leave_lane(&session);
        print_resume_hint(&session, &session_name);
        return code;
    }
    let session = std::sync::Arc::new(session);
    let code = yi_tui::run_tui(
        runtime,
        std::sync::Arc::clone(&session),
        host,
        ask_rx,
        options,
        control,
        config().theme.as_ref(),
    );
    leave_lane(&session);
    print_resume_hint(&session, &session_name);
    code
}

/// The console's [`yi_console::Restart`]: only an installed console restarts, as only an installed
/// server hands over, and only onto a file that answers `--version`; `due` records the yes.
#[cfg(feature = "tui")]
fn restart_check(due: &std::sync::Arc<std::sync::atomic::AtomicBool>) -> yi_console::Restart {
    let (installed, due) = (crate::update::runs_installed(), std::sync::Arc::clone(due));
    std::sync::Arc::new(move || {
        let boot = yi_runtime::image::boot();
        boot.stale().filter(|_| installed)?;
        let path = boot.path.display();
        let answered = yi_runtime::image::version(&boot.path).map(drop).map_err(|why| {
            format!("{path} was replaced, but the new file does not start ({why}); this console keeps running")
        });
        due.store(answered.is_ok(), std::sync::atomic::Ordering::SeqCst);
        Some(answered)
    })
}

#[cfg(feature = "tui")]
fn control(args: &Args) -> Result<Option<yi_tui::drive::Control>, i32> {
    let Some(path) = &args.control else {
        return Ok(None);
    };
    if args.headless {
        eprintln!("error: --control drives an interactive run; a headless one reads --keys");
        return Err(2);
    }
    yi_tui::drive::Control::connect(std::path::Path::new(path))
        .map(Some)
        .map_err(|error| {
            eprintln!("error: --control {path}: {error}");
            2
        })
}

/// The exact command that brings this session back, printed only for a session
/// that recorded something: resuming an empty one reads as a broken suggestion.
#[cfg(feature = "tui")]
fn print_resume_hint(session: &yi_runtime::AgentSession, id: &str) {
    if session.messages().is_empty() {
        return;
    }
    eprintln!();
    crate::tty::eprint_dim(&format!("Resume this session with `yi --session {id}`"));
}

/// The quit line says where the work is before the slot is handed back.
#[cfg(feature = "tui")]
fn leave_lane(session: &yi_runtime::AgentSession) {
    let lane = session.lane();
    if let Some(line) = lane.as_ref().and_then(|lane| lane.describe()) {
        crate::tty::eprint_dim(&line);
    }
    release_lane(lane.as_deref());
}

#[cfg(feature = "tui")]
fn configured_keys() -> Vec<(String, String)> {
    config()
        .keys
        .clone()
        .unwrap_or_default()
        .into_iter()
        .collect()
}

#[cfg(not(feature = "tui"))]
pub fn run_tui_command(_args: &Args, _initial_prompt: Option<String>) -> i32 {
    eprintln!("error: this build has no TUI (rebuild with the `tui` feature); use `yi ask`");
    2
}

/// Incident: forwarding the daemon's start-time config froze `model` and `permissions.mode`
/// for every later worker; a worker reads its own config unless the daemon's flags pinned one.
pub fn serve_flags(args: &Args) -> Vec<String> {
    let mut flags = Vec::new();
    if args.model_pinned {
        flags.push("--model".to_owned());
        flags.push(args.model.clone());
    }
    if let Some(dir) = &args.session_dir {
        flags.push("--session-dir".to_owned());
        flags.push(dir.clone());
    }
    let mode = match args.mode {
        yi_runtime::PermissionMode::Yolo => Some("--yolo"),
        yi_runtime::PermissionMode::Auto => Some("--auto"),
        yi_runtime::PermissionMode::Ask => Some("--confirm"),
        // The console sets it on each session it opens; as a daemon flag it would reach every later one.
        yi_runtime::PermissionMode::NoClip => None,
    };
    flags.extend(mode.filter(|_| args.mode_pinned).map(str::to_owned));
    flags
}

fn ensure_daemon(flags: &[String], socket: &std::path::Path) {
    let _span = yi_types::trace::span("console.ensure_daemon");
    if std::os::unix::net::UnixStream::connect(socket).is_ok() {
        return;
    }
    let _ = std::fs::remove_file(yi_acp::daemon::stopped_marker(socket));
    if let Err(error) = yi_acp::daemon::spawn_detached(socket, flags) {
        eprintln!("yi: could not start the daemon: {error}");
        return;
    }
    for _ in 0..600 {
        if std::os::unix::net::UnixStream::connect(socket).is_ok() {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    eprintln!("yi: the daemon did not answer within 3 s; the console will keep retrying");
}

pub fn daemon_socket(args: &Args) -> std::path::PathBuf {
    (args.socket.clone()).map_or_else(yi_runtime::slash::daemon_socket, std::path::PathBuf::from)
}

/// `yi attach`: this machine's daemon over stdin and stdout, so `ssh <host> yi attach` is a link to
/// that host's daemon; the daemon sees one more client.
pub fn run_attach(args: &Args) -> i32 {
    let socket = daemon_socket(args);
    let own = serve_flags(args);
    let flags = yi_acp::daemon::restart_flags(&socket, &own).unwrap_or(own);
    ensure_daemon(&flags, &socket);
    let stream = match std::os::unix::net::UnixStream::connect(&socket) {
        Ok(stream) => stream,
        Err(error) => {
            eprintln!(
                "yi attach: no daemon answers at {}: {error}",
                socket.display()
            );
            return 1;
        }
    };
    let mut up = match stream.try_clone() {
        Ok(up) => up,
        Err(error) => {
            eprintln!("yi attach: {error}");
            return 1;
        }
    };
    std::thread::spawn(move || {
        let _ = pump(std::io::stdin().lock(), &mut up);
        let _ = up.shutdown(std::net::Shutdown::Write);
    });
    match pump(&stream, std::io::stdout().lock()) {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("yi attach: {error}");
            1
        }
    }
}

/// Each chunk is written and flushed as it arrives. On Linux `io::copy` between a pipe and a
/// socket becomes `splice(2)`, a path the macOS suite never runs, so the relay is plain reads.
fn pump(mut from: impl std::io::Read, mut to: impl std::io::Write) -> std::io::Result<()> {
    let mut chunk = vec![0_u8; 64 * 1024];
    loop {
        let read = match from.read(&mut chunk) {
            Ok(0) => return Ok(()),
            Ok(read) => read,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        };
        to.write_all(chunk.get(..read).unwrap_or_default())?;
        to.flush()?;
    }
}

/// The link `--on HOST` runs for each connect. OpenSSH keeps one connection per host open and
/// reuses it, so a reconnect costs a channel, not a handshake; host keys are checked as configured.
#[cfg(feature = "tui")]
fn workspace_id(root: &std::path::Path) -> Option<String> {
    #[expect(
        clippy::disallowed_methods,
        reason = "the workspace id lives in the checkout's own git config, read once at console start"
    )]
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["config", "--local", "--get", "yi.workspace"])
        .output()
        .ok()?;
    let id = String::from_utf8(out.stdout).ok()?;
    let id = id.trim();
    (out.status.success() && !id.is_empty()).then(|| id.to_owned())
}

#[cfg(feature = "tui")]
fn ssh_link(host: &str, tailnet: &[String]) -> Vec<std::ffi::OsString> {
    let dir = crate::home().join(".yi/ssh");
    let control = dir.join("%C");
    let mut options = [
        "BatchMode=yes",
        "ServerAliveInterval=15",
        "ServerAliveCountMax=3",
    ]
    .map(str::to_owned)
    .to_vec();
    let mut owner_only = std::fs::DirBuilder::new();
    std::os::unix::fs::DirBuilderExt::mode(owner_only.recursive(true), 0o700);
    // Incident: OpenSSH refuses a ControlPath of 104 bytes or more outright, and `%C` expands to
    // 40; a HOME that long gets a connection per dial rather than no connection.
    let expanded = control.as_os_str().len().saturating_add(38);
    if expanded < 104 && owner_only.create(&dir).is_ok() {
        let path = format!("ControlPath={}", control.display());
        options.extend([
            "ControlMaster=auto".to_owned(),
            path,
            "ControlPersist=10m".to_owned(),
        ]);
    }
    let mut argv: Vec<std::ffi::OsString> = ["ssh", "-T"].map(Into::into).to_vec();
    argv.extend(tailnet.iter().map(Into::into));
    for option in options {
        argv.extend(["-o".into(), option.into()]);
    }
    argv.extend(["--", host, "PATH=\"$HOME/.local/bin:$PATH\" exec yi attach"].map(Into::into));
    argv
}

/// A tailnet peer's link trusts the keys Tailscale lists and bounds the first reply, so a
/// Tailscale check shows its address instead of a console that never connects.
#[cfg(feature = "tui")]
fn remote_link(host: &str) -> Result<yi_console::client::Dial, String> {
    use yi_runtime::tailnet;
    let (home, dir) = (crate::home(), crate::home().join(".yi/ssh"));
    let ssh = tailnet::ssh();
    let peer = tailnet::hostname(&ssh, host)
        .zip(tailnet::Status::read(home))
        .filter(|(target, status)| status.peer(target).is_some());
    let Some((target, status)) = peer else {
        return Ok(yi_console::client::Dial::Program(ssh_link(host, &[]), None));
    };
    tailnet::probe(ssh, host, Some(&status), &dir, tailnet::FIRST_REPLY)
        .map_err(|refused| refused.to_string())?;
    let options = tailnet::ssh_options(&target, Some(&status), &dir)
        .map_err(|error| format!("{}: {error}", dir.display()))?;
    let peer = Tailnet {
        name: host.to_owned(),
        target,
    };
    Ok(yi_console::client::Dial::Program(
        ssh_link(host, &options),
        Some(std::sync::Arc::new(peer)),
    ))
}

#[cfg(feature = "tui")]
struct Tailnet {
    name: String,
    target: String,
}

#[cfg(feature = "tui")]
impl yi_console::client::Remote for Tailnet {
    fn route(&self) -> Option<String> {
        let status = yi_runtime::tailnet::Status::read(crate::home())?;
        let route = status.peer(&self.target)?.route()?;
        Some(format!("{} · {route}", self.name))
    }

    fn explain(&self, stderr: &str) -> Option<String> {
        let status = yi_runtime::tailnet::Status::read(crate::home());
        yi_runtime::tailnet::explain(&self.target, stderr, status.as_ref())
    }
}

/// Incident: a server the console started had no `--relay`, so every restart cut a paired phone off.
/// An unreadable list counts as paired: the relay then says why no client gets in.
fn has_paired() -> bool {
    !yi_acp::pair::paired(crate::home()).is_ok_and(|list| list.clients.is_empty())
}

pub fn run_serve_command(args: &Args) -> i32 {
    if args.mode_pinned && args.mode == yi_runtime::PermissionMode::NoClip {
        eprintln!("error: --noclip is for one session; start it there with /permissions noclip");
        return 2;
    }
    let runtime = match crate::current_thread() {
        Ok(runtime) => runtime,
        Err(code) => return code,
    };
    let socket = daemon_socket(args);
    let worker_args = serve_flags(args);
    let listen = crate::shells::hosts::relay_config().listen;
    yi_acp::daemon::run_daemon(
        yi_acp::daemon::DaemonOptions {
            socket,
            worker_args,
            agent_version: env!("ARCHITECTURE_VERSION").to_owned(),
            home: crate::home().to_path_buf(),
            session_dir: crate::default_session_dir(args),
            adopt: args.adopt,
            upgrade_when_stale: crate::update::runs_installed(),
            relay: (args.flags.iter().any(|flag| flag == "relay")
                || listen.is_some()
                || has_paired())
            .then(|| yi_acp::relay::Waits {
                url: crate::shells::hosts::relay_url(),
                listen,
            }),
        },
        runtime,
    )
}

pub fn faux_replies(
    args: &Args,
) -> Result<Vec<(yi_types::message::AgentMessage, std::time::Duration)>, String> {
    let Some(path) = &args.faux else {
        let reply = yi_runtime::faux::faux_assistant_message(
            vec![yi_runtime::faux::faux_text(&format!(
                "faux: {}",
                args.prompt
            ))],
            yi_types::message::StopReason::Stop,
        );
        return Ok(vec![(reply, std::time::Duration::ZERO)]);
    };
    let source =
        std::fs::read_to_string(path).map_err(|error| format!("--faux {path}: {error}"))?;
    let replies = yi_runtime::session_store::cassette(&source)
        .map_err(|error| format!("--faux {path}: {error}"))?;
    Ok(replies)
}

#[cfg(feature = "tui")]
fn load_drive_script<S>(
    keys: &Option<String>,
    parse: impl Fn(&str) -> Result<Vec<S>, String>,
) -> Result<Vec<S>, i32> {
    let Some(path) = keys else {
        return Ok(Vec::new());
    };
    let source = std::fs::read_to_string(path).map_err(|error| {
        eprintln!("error: --keys {path}: {error}");
        2
    })?;
    parse(&source).map_err(|error| {
        eprintln!("error: --keys {path}: {error}");
        2
    })
}

/// A headless run asserts on frames, so it paints on arrival; a recording is for a person and
/// keeps the configured pace.
#[cfg(feature = "tui")]
fn reveal_pace(args: &Args) -> u16 {
    if args.headless && args.record.is_none() {
        return 0;
    }
    config()
        .tui
        .as_ref()
        .and_then(|tui| tui.pace)
        .unwrap_or(100)
}

#[cfg(feature = "tui")]
fn configured_follow() -> yi_types::config::FollowMode {
    let explicit = config().tui.as_ref().and_then(|tui| tui.follow);
    follow_mode(explicit, reduce_motion)
}

#[cfg(feature = "tui")]
fn configured_subagent_linger() -> std::time::Duration {
    let seconds = config()
        .tui
        .as_ref()
        .and_then(|tui| tui.subagent_linger_s)
        .unwrap_or(20);
    std::time::Duration::from_secs(seconds)
}

#[cfg(feature = "tui")]
fn follow_mode(
    explicit: Option<yi_types::config::FollowMode>,
    probe: impl FnOnce() -> Option<bool>,
) -> yi_types::config::FollowMode {
    use yi_types::config::FollowMode;
    explicit.unwrap_or_else(|| match probe() {
        Some(true) => FollowMode::Still,
        _ => FollowMode::Page,
    })
}

#[cfg(all(feature = "tui", target_os = "macos"))]
fn reduce_motion_plist(bytes: &[u8]) -> Option<bool> {
    if bytes.starts_with(b"bplist00") {
        return binary_reduce_motion(bytes);
    }
    let text = std::str::from_utf8(bytes).ok()?;
    let (_, tail) = text.split_once("<key>reduceMotion</key>")?;
    let tail = tail.split("<key>").next()?;
    if ["<true/>", "<true />", "<integer>1</integer>"]
        .iter()
        .any(|tag| tail.contains(tag))
    {
        Some(true)
    } else if ["<false/>", "<false />", "<integer>0</integer>"]
        .iter()
        .any(|tag| tail.contains(tag))
    {
        Some(false)
    } else {
        None
    }
}

#[cfg(all(feature = "tui", target_os = "macos"))]
fn binary_reduce_motion(bytes: &[u8]) -> Option<bool> {
    let trailer = bytes.len().checked_sub(32)?;
    let offset_size = usize::from(*bytes.get(trailer.checked_add(6)?)?);
    let ref_size = usize::from(*bytes.get(trailer.checked_add(7)?)?);
    let root = be_uint(bytes, trailer.checked_add(16)?, 8)?;
    let offset_table = be_uint(bytes, trailer.checked_add(24)?, 8)?;
    let object_at = |index: usize| {
        let at = offset_table.checked_add(index.checked_mul(offset_size)?)?;
        be_uint(bytes, at, offset_size)
    };
    let (kind, count, keys) = binary_object(bytes, object_at(root)?)?;
    if kind != 0x0d {
        return None;
    }
    let values = keys.checked_add(count.checked_mul(ref_size)?)?;
    for index in 0..count {
        let key_at = keys.checked_add(index.checked_mul(ref_size)?)?;
        let key = object_at(be_uint(bytes, key_at, ref_size)?)?;
        if !binary_string_is(bytes, key, b"reduceMotion") {
            continue;
        }
        let value_at = values.checked_add(index.checked_mul(ref_size)?)?;
        let value = object_at(be_uint(bytes, value_at, ref_size)?)?;
        return match bytes.get(value) {
            Some(0x09) => Some(true),
            Some(0x08) => Some(false),
            Some(0x10) => bytes.get(value.checked_add(1)?).map(|int| *int != 0),
            _ => None,
        };
    }
    None
}

#[cfg(all(feature = "tui", target_os = "macos"))]
fn binary_object(bytes: &[u8], at: usize) -> Option<(u8, usize, usize)> {
    let marker = *bytes.get(at)?;
    let kind = marker >> 4;
    let short = usize::from(marker & 0x0f);
    if short < 15 {
        return Some((kind, short, at.checked_add(1)?));
    }
    let integer = *bytes.get(at.checked_add(1)?)?;
    if integer >> 4 != 1 {
        return None;
    }
    let width = 1usize.checked_shl(u32::from(integer & 0x0f))?;
    let start = at.checked_add(2)?;
    let count = be_uint(bytes, start, width)?;
    Some((kind, count, start.checked_add(width)?))
}

#[cfg(all(feature = "tui", target_os = "macos"))]
fn binary_string_is(bytes: &[u8], at: usize, expected: &[u8]) -> bool {
    let Some((0x05, count, start)) = binary_object(bytes, at) else {
        return false;
    };
    start
        .checked_add(count)
        .and_then(|end| bytes.get(start..end))
        == Some(expected)
}

#[cfg(all(feature = "tui", target_os = "macos"))]
fn be_uint(bytes: &[u8], at: usize, size: usize) -> Option<usize> {
    let end = at.checked_add(size)?;
    bytes.get(at..end)?.iter().try_fold(0usize, |value, byte| {
        value.checked_mul(256)?.checked_add(usize::from(*byte))
    })
}

#[cfg(all(feature = "tui", target_os = "macos"))]
fn reduce_motion() -> Option<bool> {
    reduce_motion_in(&crate::update::absolute_home().ok()?)
}

#[cfg(all(feature = "tui", target_os = "macos"))]
fn reduce_motion_in(home: &std::path::Path) -> Option<bool> {
    let path = home.join("Library/Preferences/com.apple.universalaccess.plist");
    reduce_motion_plist(&std::fs::read(path).ok()?)
}

#[cfg(all(feature = "tui", not(target_os = "macos")))]
fn reduce_motion() -> Option<bool> {
    None
}

#[cfg(feature = "tui")]
fn configured_engine() -> yi_types::config::BrowserEngine {
    config()
        .browser
        .as_ref()
        .and_then(|browser| browser.engine)
        .unwrap_or_default()
}

/// The chosen engine's pin: Moli's is Yi's own row, Chrome's the optional plugin's; None on a
/// target it pins no build for.
#[cfg(feature = "tui")]
fn chrome_pin() -> Option<yi_console::browser::Pinned> {
    let home = crate::update::absolute_home().ok()?;
    let pin = match configured_engine() {
        yi_types::config::BrowserEngine::Moli => &yi_runtime::plugin::ENGINE,
        yi_types::config::BrowserEngine::Chrome => yi_runtime::plugin::Plugin::named("chrome")?,
    };
    Some(yi_console::browser::Pinned {
        program: pin.program(&home)?,
        version: pin.version.to_owned(),
        dir: pin.dir(&home),
    })
}

#[cfg(feature = "tui")]
fn native_assist(args: &Args) -> Option<(yi_tui::assist::AssistSettings, std::path::PathBuf)> {
    let settings = yi_tui::assist::AssistSettings::from_tui(config().tui.as_ref());
    (!args.headless).then(|| (settings, default_session_dir(args)))
}

/// `yi console` — the workspace shell, an ACP client over the serve daemon.
#[cfg(feature = "tui")]
pub fn run_console_command(args: &Args) -> i32 {
    let console = crate::config().console.clone().unwrap_or_default();
    // A headless drive keeps the title off unless the config asks, so its frames hold still.
    let title = if console.title_intro.unwrap_or(!args.headless) {
        let seed = yi_console::model::now_ms();
        let weights = console
            .title_weights
            .filter(|map| !map.is_empty())
            .map(|map| map.into_iter().collect());
        match yi_console::TitleOptions::new(weights, seed) {
            Ok(title) => Some(title),
            Err(unknown) => {
                eprintln!("error: {unknown}");
                return 2;
            }
        }
    } else {
        None
    };
    let socket = daemon_socket(args);
    let refused = std::cell::Cell::new(false);
    let dial = |host: &str| remote_link(host).inspect_err(|_| refused.set(true));
    let (remote, root) = match crate::commands::bind::remote(args, dial) {
        Ok(Some((host, path))) => (Some(host), path),
        Ok(None) => (None, effective_cwd(args).display().to_string()),
        Err(why) => {
            eprintln!("error: {why}");
            return if refused.get() { 1 } else { 2 };
        }
    };
    let remote = remote.as_deref();
    let ensure = (!args.headless && remote.is_none()).then(|| {
        let args = args.clone();
        let socket = socket.clone();
        std::sync::Arc::new(move || {
            let Some(flags) = yi_acp::daemon::restart_flags(&socket, &serve_flags(&args)) else {
                return;
            };
            ensure_daemon(&flags, &socket);
        }) as yi_console::client::RespawnDaemon
    });
    let link = match remote.map(remote_link) {
        None => yi_console::client::Dial::Socket(socket.clone()),
        Some(Ok(link)) => link,
        Some(Err(said)) => {
            eprintln!("yi: {said}");
            return 1;
        }
    };
    let due = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let options = yi_console::ConsoleOptions {
        link,
        version: env!("ARCHITECTURE_VERSION").to_owned(),
        update_daemon: remote.map_or_else(
            || "yi update".to_owned(),
            |host| format!("ssh {host} yi update"),
        ),
        root,
        autostart: !args.headless,
        auto_side: config()
            .console
            .as_ref()
            .and_then(|console| console.auto_side)
            .unwrap_or(true),
        auto_watch: config()
            .console
            .as_ref()
            .and_then(|console| console.auto_watch)
            .unwrap_or(false),
        sound: !args.headless
            && config()
                .console
                .as_ref()
                .and_then(|console| console.sound)
                .unwrap_or(true),
        title,
        open_apps: config()
            .open
            .iter()
            .flatten()
            .map(|app| app.name.clone())
            .collect(),
        sidebar: console
            .sidebar
            .map_or(yi_console::model::SidebarMode::Rail, Into::into),
        project_order: saved_project_order(&config()),
        pace: reveal_pace(args),
        follow: configured_follow(),
        subagent_linger: configured_subagent_linger(),
        assist: native_assist(args),
        browser: config()
            .browser
            .as_ref()
            .and_then(|browser| browser.path.as_ref())
            .map(std::path::PathBuf::from),
        engine: configured_engine(),
        chrome_pin: chrome_pin(),
        home: std::env::var("HOME").ok(),
        remote: remote.map(|host| yi_console::model::RemoteHome {
            host: host.to_owned(),
            ssh: host.to_owned(),
            workspace: workspace_id(&effective_cwd(args)),
        }),
        theme: config().theme.clone(),
        mode: args
            .mode_explicit
            .then(|| yi_runtime::gate::mode_label(args.mode).to_owned()),
        ensure_daemon: ensure,
        restart: Some(restart_check(&due)),
    };
    let control = match control(args) {
        Ok(control) => control,
        Err(code) => return code,
    };
    if !args.headless && remote.is_none() {
        let own = serve_flags(args);
        let flags = yi_acp::daemon::restart_flags(&socket, &own).unwrap_or(own);
        ensure_daemon(&flags, &socket);
    }
    if args.headless {
        let script = match load_drive_script(&args.keys, yi_console::parse_script) {
            Ok(script) => script,
            Err(code) => return code,
        };
        let common = drive_common(args);
        let drive = yi_console::DriveOptions {
            script,
            frames_dir: common.frames_dir,
            record: common.record,
            deadline_secs: common.deadline_secs,
            width: common.width,
            height: common.height,
        };
        return yi_console::run_headless(&options, drive);
    }
    let code = yi_console::run_console(&options, control);
    if !due.load(std::sync::atomic::Ordering::SeqCst) {
        return code;
    }
    // Invariant: the console has given the terminal back, so the file it becomes takes it over.
    eprintln!(
        "error: {}",
        yi_runtime::image::exec(std::env::args_os().skip(1))
    );
    1
}

#[cfg(feature = "tui")]
struct DriveCommon {
    frames_dir: Option<std::path::PathBuf>,
    record: Option<std::path::PathBuf>,
    deadline_secs: u64,
    width: u16,
    height: u16,
}

#[cfg(feature = "tui")]
fn drive_common(args: &Args) -> DriveCommon {
    DriveCommon {
        frames_dir: args.frames.clone().map(std::path::PathBuf::from),
        record: args.record.clone().map(std::path::PathBuf::from),
        deadline_secs: args.deadline.unwrap_or(60),
        width: args.size.map_or(80, |(cols, _)| cols),
        height: args.size.map_or(24, |(_, rows)| rows),
    }
}

#[cfg(not(feature = "tui"))]
pub fn run_console_command(_args: &Args) -> i32 {
    eprintln!("error: this build has no console (rebuild with the `tui` feature)");
    2
}

pub(crate) fn session_extensions(
    args: &crate::Args,
    work: &std::path::Path,
    context_window: u64,
) -> yi_runtime::ExtensionHost {
    yi_runtime::ext::install(yi_runtime::ExtOptions {
        context_window,
        cwd: work.to_path_buf(),
        home: crate::home().to_path_buf(),
        mode: args.mode,
        user_system: args.system.clone(),
        schema_instruction: crate::schema(args)
            .and_then(Result::ok)
            .map(|schema| schema.instruction()),
        global_skills: crate::config()
            .skills
            .as_ref()
            .and_then(|skills| skills.global.clone())
            .unwrap_or_default(),
        pointer: None,
        source: yi_source()
            .and_then(|path| yi_runtime::ext::source_line(&path, env!("ARCHITECTURE_VERSION"))),
        can_delegate: true,
    })
}

pub(crate) fn yi_source() -> Option<std::path::PathBuf> {
    yi_runtime::skills::source(crate::home())
}

#[cfg(all(test, feature = "tui"))]
mod tests {
    use yi_types::config::FollowMode;

    #[test]
    fn follow_precedence_reads_the_os_once_only_when_config_is_unset() {
        let calls = std::cell::Cell::<usize>::new(0);
        let probe = || {
            calls.set(calls.get().saturating_add(1));
            Some(true)
        };
        assert_eq!(super::follow_mode(None, probe), FollowMode::Still);
        assert_eq!(calls.get(), 1);
        assert_eq!(super::follow_mode(None, || Some(false)), FollowMode::Page);
        assert_eq!(super::follow_mode(None, || None), FollowMode::Page);
        assert_eq!(
            super::follow_mode(Some(FollowMode::Slide), || Some(true)),
            FollowMode::Slide
        );
    }
    #[test]
    #[expect(
        clippy::disallowed_methods,
        reason = "the fixture is a real checkout, made and configured by git itself"
    )]
    fn a_joined_console_carries_the_checkouts_own_workspace_id()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(format!(
            "../../target/yi-workspace-id-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir)?;
        let git = |args: &[&str]| {
            std::process::Command::new("git")
                .arg("-C")
                .arg(&dir)
                .args(args)
                .output()
        };
        git(&["init", "-q"])?;
        let bare = super::workspace_id(&dir);
        git(&["config", "--local", "yi.workspace", "ws-7f3a"])?;
        let bound = super::workspace_id(&dir);
        std::fs::remove_dir_all(&dir)?;
        assert_eq!(bare, None);
        assert_eq!(bound.as_deref(), Some("ws-7f3a"));
        Ok(())
    }
    #[cfg(target_os = "macos")]
    #[test]
    fn reduce_motion_reads_xml_and_binary_plists() {
        let xml = |value: &str| {
            format!(
                "<?xml version=\"1.0\"?><plist><dict><key>reduceMotion</key>{value}</dict></plist>"
            )
        };
        assert_eq!(
            super::reduce_motion_plist(xml("<true/>").as_bytes()),
            Some(true)
        );
        assert_eq!(
            super::reduce_motion_plist(xml("<false/>").as_bytes()),
            Some(false)
        );
        let binary = [
            0x62, 0x70, 0x6c, 0x69, 0x73, 0x74, 0x30, 0x30, 0xd1, 0x01, 0x02, 0x5c, 0x72, 0x65,
            0x64, 0x75, 0x63, 0x65, 0x4d, 0x6f, 0x74, 0x69, 0x6f, 0x6e, 0x09, 0x08, 0x0b, 0x18,
            0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x01, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
            0x00, 0x03, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
            0x00, 0x00, 0x00, 0x19,
        ];
        assert_eq!(super::reduce_motion_plist(&binary), Some(true));
        let mut disabled = binary;
        disabled[24] = 0x08;
        assert_eq!(super::reduce_motion_plist(&disabled), Some(false));
        let integer = |value: u8| {
            let mut bytes = binary.to_vec();
            bytes.splice(24..25, [0x10, value]);
            if let Some(last) = bytes.last_mut() {
                *last = 0x1a;
            }
            bytes
        };
        assert_eq!(super::reduce_motion_plist(&integer(1)), Some(true));
        assert_eq!(super::reduce_motion_plist(&integer(0)), Some(false));
        assert_eq!(super::reduce_motion_plist(b"bplist00"), None);
        assert_eq!(
            super::reduce_motion_plist(xml("<integer>1</integer>").as_bytes()),
            Some(true)
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn reduce_motion_reads_the_plist_under_home() -> Result<(), Box<dyn std::error::Error>> {
        let tmp = crate::plan::scratch::Scratch::new("yi-reduce-motion")?;
        let home: &std::path::Path = &tmp;
        let prefs = home.join("Library/Preferences");
        std::fs::create_dir_all(&prefs)?;
        assert_eq!(super::reduce_motion_in(home), None);
        std::fs::write(
            prefs.join("com.apple.universalaccess.plist"),
            "<plist><dict><key>reduceMotion</key><true/></dict></plist>",
        )?;
        assert_eq!(super::reduce_motion_in(home), Some(true));
        Ok(())
    }
}

#[cfg(feature = "tui")]
fn saved_project_order(config: &yi_types::config::UserConfig) -> Vec<String> {
    config
        .console
        .as_ref()
        .and_then(|console| console.project_order.clone())
        .unwrap_or_default()
}

#[cfg(all(test, feature = "tui"))]
mod project_order_tests {
    #[test]
    fn the_console_reads_its_saved_project_order_from_config_json()
    -> Result<(), Box<dyn std::error::Error>> {
        let raw = r#"{"console":{"projectOrder":["/tmp/other-root","/tmp/demo-root"]}}"#;
        let (config, _) = yi_types::config::parse(raw)?;
        assert_eq!(
            super::saved_project_order(&config),
            ["/tmp/other-root", "/tmp/demo-root"]
        );
        Ok(())
    }
}
