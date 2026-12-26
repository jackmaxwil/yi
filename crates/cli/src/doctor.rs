//! `yi doctor`: the invariants a session assumes, as one table, each row checked and the safe
//! ones repaired on `--fix` (plan 2026-09-05 §3.B).

use std::path::{Path, PathBuf};

use crate::user_config::{last_good, read_at, read_config};
use crate::{Args, effective_cwd};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Status {
    Ok,
    Fail,
    Fixed,
}

struct Finding {
    status: Status,
    detail: String,
}

fn ok(detail: impl Into<String>) -> Finding {
    Finding {
        status: Status::Ok,
        detail: detail.into(),
    }
}

fn fail(detail: impl Into<String>) -> Finding {
    Finding {
        status: Status::Fail,
        detail: detail.into(),
    }
}

struct Site {
    home: PathBuf,
    cwd: PathBuf,
    sessions: PathBuf,
    fix: bool,
    lane_slots: Option<u8>,
    socket: PathBuf,
    tls_host: Option<String>,
}

type Check = fn(&Site) -> Finding;

/// The rows, in the order a reader wants them: what the process is, then what it owns.
const ROWS: [(&str, Check); 20] = [
    ("host", host_environment),
    ("home", home_absolute),
    ("config", config_parses),
    ("classifier", classifier_answers),
    ("catalog", catalog_age),
    ("providers", custom_providers),
    ("exa", exa_credential),
    ("python-runtime", python_runtime_present),
    ("kernel-toolchain", kernel_toolchain),
    ("kernel-boot", kernel_boot),
    ("daemon-socket", socket_alive_or_absent),
    ("daemon-ledger", ledger_roots_exist),
    ("lanes", lanes_consistent),
    ("claude-memory", claude_memory),
    ("cache", cache_reads),
    ("sandbox-listeners", sandbox_listeners),
    ("plugins", plugins_pinned),
    ("tls", tls_negotiated),
    ("exec-tools", exec_tools),
    ("last-good", config_last_good),
];

fn claude_memory(site: &Site) -> Finding {
    let memory = yi_runtime::memory::claude::tally(&site.home, &site.cwd);
    if !yi_runtime::memory::claude::enabled(&site.home) {
        return ok(format!(
            "memory.importClaude is off; `yi memory import-claude` still runs it · {}",
            memory.line()
        ));
    }
    ok(memory.line())
}

/// Never a failure: where yi runs decides what a contained command and a placement can reach.
fn host_environment(_site: &Site) -> Finding {
    ok(yi_runtime::host::facts().line())
}

fn home_absolute(site: &Site) -> Finding {
    if site.home.as_os_str().is_empty() {
        fail("HOME is not set")
    } else if site.home.is_absolute() {
        ok(site.home.display().to_string())
    } else {
        fail(format!("{} is relative", site.home.display()))
    }
}

fn config_parses(site: &Site) -> Finding {
    if !site.home.join(".yi/config.json").exists() {
        return ok("none yet; `yi setup` writes one");
    }
    match read_config(&site.home) {
        Ok((_, migrations)) => ok(migrations
            .iter()
            .fold(String::from("~/.yi/config.json"), |row, migration| {
                format!("{row}; {migration}")
            })),
        Err(error) => fail(error),
    }
}

fn config_last_good(site: &Site) -> Finding {
    let shadow = yi_runtime::settings::last_good_path(&site.home);
    match read_config(&site.home).map(|_| read_at(&shadow)) {
        Ok(Ok((_, Some(_)))) => ok(format!("{} loads", shadow.display())),
        Ok(Ok((_, None))) => ok("none kept yet; the next start that loads config.json keeps one"),
        Ok(Err(error)) => fail(format!("{error}; this build has no copy to start on")),
        Err(error) => match last_good(&site.home, error) {
            Ok((_, text)) => fail(text),
            Err(_) => fail("no copy loads, so Yi does not start until config.json does"),
        },
    }
}

fn classifier_answers(site: &Site) -> Finding {
    let Ok((config, _)) = read_config(&site.home) else {
        return ok("see config");
    };
    let at = match yi_runtime::classifier::arm(&config) {
        yi_runtime::classifier::Armed::Off => {
            return ok("off; set `models.classifier` to turn it on");
        }
        yi_runtime::classifier::Armed::Refused(why) => return fail(why),
        yi_runtime::classifier::Armed::At(at) => at,
    };
    let Some(key) = yi_runtime::auth::stored_key(&site.home, "openrouter") else {
        return fail(format!(
            "{} at {} needs an OpenRouter key; {}",
            at.model,
            at.url,
            yi_runtime::auth::missing_message("openrouter")
        ));
    };
    match yi_runtime::classifier::probe(&at, Some(key.expose())) {
        Ok(ms) => ok(format!(
            "{} at {} answered in {ms} ms; judged commands, the working directory and screened outside text leave the machine",
            at.model, at.url
        )),
        Err(error) => fail(format!(
            "{} at {} did not answer: {error}; check the network, the key (`yi auth openrouter`) and `classifier.url`",
            at.model, at.url
        )),
    }
}

fn catalog_age(site: &Site) -> Finding {
    let config = read_config(&site.home)
        .map(|(config, _)| config)
        .unwrap_or_default();
    let dir = site.home.join(".yi/catalog");
    let rejected = yi_runtime::catalog_rejected(&dir);
    if let Some(first) = rejected.first() {
        return fail(format!(
            "did not load: {first} ({} in all); `yi catalog refresh`",
            rejected.len()
        ));
    }
    let Some(hours) = crate::catalog::refresh_hours(config.catalog.as_ref()) else {
        return ok("refresh off (`catalog.enabled: false`); caches stay as last written");
    };
    let now = crate::catalog::clock();
    let stale: Vec<String> = yi_runtime::CATALOG_PROVIDERS
        .iter()
        .filter(|provider| {
            yi_runtime::catalog_age(&dir, provider, now).is_some()
                && yi_runtime::catalog_is_stale(&dir, provider, hours, now)
        })
        .map(|provider| (*provider).to_owned())
        .collect();
    if stale.is_empty() {
        ok("bundled floor, caches current and younger than the refresh age")
    } else {
        fail(format!(
            "{} older than {hours}h or an older schema; `yi catalog refresh`",
            stale.join(", ")
        ))
    }
}

fn exa_credential(site: &Site) -> Finding {
    if std::env::var("EXA_API_KEY").is_ok_and(|value| !value.is_empty()) {
        return ok("key from EXA_API_KEY");
    }
    if yi_runtime::auth::stored_key(&site.home, "exa").is_some() {
        return ok("key from the yi-oauth store in ~/.yi/providers/tokens");
    }
    ok("no Exa key; web_search uses today's search path")
}

/// A custom provider whose key resolves nowhere is a session that would refuse at its first turn.
fn custom_providers(site: &Site) -> Finding {
    let Ok((config, _)) = read_config(&site.home) else {
        return ok("see config");
    };
    let Some(providers) = config.providers else {
        return ok("none declared; `providers` in config.json adds one");
    };
    yi_runtime::set_custom_providers(&providers);
    let (mut rows, mut missing) = (Vec::new(), false);
    for (id, provider) in providers.iter() {
        let from = if let Some(variable) = (provider.api_key_env.as_deref())
            .filter(|variable| std::env::var(variable).is_ok_and(|value| !value.is_empty()))
        {
            format!("key from {variable}")
        } else if provider
            .api_key
            .as_deref()
            .is_some_and(|key| !key.is_empty())
        {
            "key from apiKey".to_owned()
        } else if yi_runtime::auth::stored_key(&site.home, id).is_some() {
            "key from the yi-oauth store in ~/.yi/providers/tokens".to_owned()
        } else {
            missing = true;
            match provider.api_key_env.as_deref() {
                Some(variable) => format!("no key (export {variable})"),
                None => "no key (set apiKeyEnv)".to_owned(),
            }
        };
        let models = match provider.models.len() {
            0 => match yi_runtime::dynamic_model_count(id) {
                Ok(0) => "dynamic models: none".to_owned(),
                Ok(count) => format!("{count} dynamic models"),
                Err(error) => {
                    missing = true;
                    format!("dynamic models: {error}")
                }
            },
            1 => "1 model".to_owned(),
            count => format!("{count} models"),
        };
        rows.push(format!(
            "{id} {models} at {} over {}, {from}",
            provider.base_url,
            provider.api.unwrap_or_default().wire()
        ));
    }
    if missing {
        fail(rows.join("; "))
    } else {
        ok(rows.join("; "))
    }
}

/// Invariant: the root the kernel installs from holds a tree (#278: a binary away from its
/// checkout resolved to the build machine's path). `--fix` unpacks the embed under ~/.yi.
fn python_runtime_present(site: &Site) -> Finding {
    let root = yi_runtime::python_root();
    if root.join("yi_runtime").is_dir() || root.join("skills").is_dir() {
        return ok(root.display().to_string());
    }
    if site.fix {
        return match yi_runtime::unpack_embedded_python(&site.home) {
            Ok(root) => Finding {
                status: Status::Fixed,
                detail: format!("embedded runtime unpacked to {}", root.display()),
            },
            Err(error) => fail(error),
        };
    }
    fail(format!(
        "{} holds neither yi_runtime nor skills; `yi doctor --fix` unpacks the embed",
        root.display()
    ))
}

fn kernel_toolchain(site: &Site) -> Finding {
    match yi_runtime::doctor_toolchain(&site.home) {
        Ok(detail) => ok(detail),
        Err(error) => fail(error),
    }
}

/// Builds under `--fix` (the trial adapter's install step), then boots a real kernel and times it.
fn kernel_boot(site: &Site) -> Finding {
    match yi_runtime::doctor_boot(&site.home, site.fix) {
        Ok((true, detail)) => Finding {
            status: Status::Fixed,
            detail,
        },
        Ok((false, detail)) => ok(detail),
        Err(error) => fail(error),
    }
}

fn served(socket: &Path) -> String {
    use serde_json::Value;
    let hello = serde_json::json!({"jsonrpc": "2.0", "id": 1, "method": "initialize",
        "params": {"protocolVersion": yi_acp::PROTOCOL_VERSION,
            "_meta": {"yi": {"probe": true}}}});
    let answer = crate::worker::ask(
        socket,
        &hello.to_string(),
        std::time::Duration::from_secs(2),
    );
    let Ok(answer) = answer else {
        return "daemon answers".to_owned();
    };
    let version = answer.pointer("/info/version").and_then(Value::as_str);
    let pid = crate::ps::query(socket, std::time::Duration::from_secs(2))
        .and_then(|ps| ps.get("pid").and_then(Value::as_u64));
    let mut said = format!(
        "daemon answers: yi {}{}; stop it with `yi kill`",
        version.unwrap_or("of unknown version"),
        pid.map_or_else(String::new, |pid| format!(" (pid {pid})"))
    );
    let waiting = answer
        .pointer("/_meta/yi/upgrade/waiting")
        .and_then(Value::as_array);
    let waiting: Vec<&str> = waiting
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    if !waiting.is_empty() {
        said = format!(
            "{said}; moves onto the installed build once these finish: {}",
            waiting.join("; ")
        );
    }
    said
}

/// Invariant: `--socket` names the file this row removes, so the row judges what it is before it
/// unlinks it; a path that is not a socket is reported and left alone.
fn socket_alive_or_absent(site: &Site) -> Finding {
    use std::os::unix::fs::FileTypeExt;
    let path = &site.socket;
    if !path.exists() {
        return ok("no daemon");
    }
    if std::os::unix::net::UnixStream::connect(path).is_ok() {
        return ok(served(path));
    }
    let is_socket = std::fs::metadata(path)
        .map(|meta| meta.file_type().is_socket())
        .unwrap_or(false);
    if !is_socket {
        return fail("not a socket; left alone");
    }
    if site.fix {
        return match std::fs::remove_file(path) {
            Ok(()) => Finding {
                status: Status::Fixed,
                detail: "dead socket file removed".to_owned(),
            },
            Err(error) => fail(format!("dead socket file, not removable: {error}")),
        };
    }
    fail("dead socket file; `yi doctor --fix` removes it")
}

/// Invariant: a ledger row names a cwd a session can be resumed in; the daemon owns the file
/// (D118), so a gone root is reported here and pruned there.
fn ledger_roots_exist(site: &Site) -> Finding {
    let path = site.socket.with_extension("ledger.json");
    let Ok(raw) = std::fs::read(&path) else {
        return ok("no ledger");
    };
    let Ok(ledger) = serde_json::from_slice::<yi_types::acp::DaemonLedger>(&raw) else {
        return fail(format!("{} does not parse", path.display()));
    };
    let gone: Vec<String> = ledger
        .sessions
        .iter()
        .filter(|(_, entry)| !Path::new(&entry.cwd).is_dir())
        .map(|(id, entry)| format!("{id} ({})", entry.cwd))
        .collect();
    if gone.is_empty() {
        ok(format!("{} rows, every root exists", ledger.sessions.len()))
    } else {
        fail(format!(
            "{} row(s) whose root is gone: {}",
            gone.len(),
            gone.join(", ")
        ))
    }
}

fn lanes_consistent(site: &Site) -> Finding {
    use yi_runtime::lane::{LaneError, Pool, SlotView, TreeState, land::lane_line};
    let Some(slots) = site.lane_slots else {
        return ok("see config");
    };
    let pool = match Pool::open(&site.home, &site.cwd, slots) {
        Ok(pool) => pool,
        Err(LaneError::NotARepo(_)) => return ok("not a repository"),
        Err(LaneError::NoWorkTree(_)) => {
            return ok(
                "no lanes: the git directory is not the `.git` folder of a work tree around it",
            );
        }
        Err(error) => return fail(error.to_string()),
    };
    let views = match pool.list() {
        Ok(views) => views,
        Err(error) => return fail(error.to_string()),
    };
    let (mut fixed, mut left, mut kept) = (Vec::new(), Vec::new(), Vec::new());
    for view in &views {
        let SlotView::Orphan { slot, holder, .. } = view else {
            continue;
        };
        // Invariant: a safe repair loses nothing; uncommitted work is reaped only by name.
        let lossless = matches!(
            holder.tree,
            TreeState::Known {
                modified: 0,
                untracked: 0,
                ..
            }
        );
        if !lossless {
            kept.push(format!(
                "{}; `doctor --fix` keeps it",
                lane_line(view, None)
            ));
        } else if site.fix {
            match pool.reap(*slot) {
                Ok(note) => fixed.push(note),
                Err(error) => left.push(format!("{}: {error}", lane_line(view, None))),
            }
        } else {
            left.push(format!("{}; `yi lanes reap {slot}`", lane_line(view, None)));
        }
    }
    if !left.is_empty() {
        return fail(left.join("; "));
    }
    let status = if fixed.is_empty() {
        Status::Ok
    } else {
        Status::Fixed
    };
    fixed.extend(kept);
    if fixed.is_empty() {
        return ok(format!("{} slot(s) consistent", views.len()));
    }
    Finding {
        status,
        detail: fixed.join("; "),
    }
}

/// Never a failure: a session's history is not install health and the user cannot clear it.
/// The newest session here, read line by line and never repaired, since it may be live.
fn cache_reads(site: &Site) -> Finding {
    let dir = site
        .sessions
        .join(yi_runtime::session_store::session_directory_name(
            &site.cwd.to_string_lossy(),
        ));
    let newest = std::fs::read_dir(&dir).ok().and_then(|files| {
        files
            .flatten()
            .map(|file| file.path())
            .filter(|path| path.extension().is_some_and(|ext| ext == "jsonl"))
            .max()
    });
    let Some(path) = newest else {
        return ok("no session here");
    };
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) => return ok(format!("{} unreadable: {error}", path.display())),
    };
    let mut tracker = yi_runtime::cache_miss::MissTracker::default();
    let mut causes = std::collections::BTreeMap::<&str, u32>::new();
    let mut notice = None;
    for line in text.lines() {
        let Ok(value) = serde_json::from_str::<serde_json::Value>(line) else {
            continue;
        };
        if value["kind"] != "entry" || value.get("lane").is_some_and(|lane| lane != "main") {
            continue;
        }
        let Ok(entry) = serde_json::from_value(value) else {
            continue;
        };
        if let Some(cause) = tracker.observe_entry(&entry) {
            *causes.entry(cause.label()).or_default() += 1;
        }
        notice = notice.or_else(|| tracker.take_notice());
    }
    let misses: Vec<String> = causes
        .iter()
        .map(|(cause, count)| format!("{cause} {count}"))
        .collect();
    let name = path.file_stem().unwrap_or_default().to_string_lossy();
    let row = format!("session {name}: misses [{}]", misses.join(", "));
    ok(notice.map_or(row.clone(), |notice| format!("{row}; {notice}")))
}

/// Never a failure: every profile gives a contained process loopback, which on Seatbelt is each
/// address of this host, so these listeners are open to it. Only macOS has that sandbox.
fn sandbox_listeners(_site: &Site) -> Finding {
    ok(yi_runtime::sandbox_listeners())
}

/// A plugin installed at a version this yi does not pin is off until a sync, and says so here.
fn plugins_pinned(site: &Site) -> Finding {
    use yi_runtime::plugin::{PLUGINS, State, stale_line, state};
    let (mut installed, mut stale) = (Vec::new(), Vec::new());
    for plugin in &PLUGINS {
        match state(plugin, &site.home) {
            State::Installed(_) => installed.push(format!("{} {}", plugin.name, plugin.version)),
            State::Stale(versions) => {
                stale.push(format!("{} {}", plugin.name, stale_line(plugin, &versions)))
            }
            State::OnPath(_) | State::Missing | State::Unsupported => {}
        }
    }
    if !stale.is_empty() {
        return fail(stale.join("; "));
    }
    if installed.is_empty() {
        return ok("none installed by yi; `yi plugin list` names them");
    }
    ok(installed.join(", "))
}

fn tls_negotiated(site: &Site) -> Finding {
    let Some(host) = site.tls_host.as_deref() else {
        return ok("not probed; pass --tls-host <host> to check the negotiated group");
    };
    let result = (|| {
        let pem = yi_runtime::roots::system_pem()?;
        let roots = yi_runtime::roots::root_store(&pem)?;
        let config = yi_runtime::tls::client_config(roots)?;
        yi_runtime::tls::negotiated_group(std::sync::Arc::new(config), host)
    })();
    match result {
        Ok(group) => ok(group),
        Err(error) => fail(error),
    }
}
fn exec_tools(site: &Site) -> Finding {
    let (tools, skipped) = yi_runtime::discover_exec_tools(&site.home.join(".yi/tools"));
    if skipped.is_empty() {
        return if tools.is_empty() {
            ok("none installed")
        } else {
            ok(format!("{} loaded", tools.len()))
        };
    }
    let reasons = skipped
        .iter()
        .map(|skipped| format!("{}: {}", skipped.path.display(), skipped.reason))
        .collect::<Vec<_>>()
        .join("; ");
    fail(format!("{} loaded; skipped {reasons}", tools.len()))
}

/// Runs before the config loads, so a config that will not parse is a row, not a death.
pub(crate) fn early() {
    if std::env::args().nth(1).as_deref() != Some("doctor") {
        return;
    }
    match crate::parse_args() {
        Ok(args) => std::process::exit(crate::dispatch(args)),
        Err(error) => {
            eprintln!("error: {error}");
            std::process::exit(2);
        }
    }
}

pub(crate) fn run(args: &Args) -> i32 {
    let home = crate::home().to_path_buf();
    let config = read_config(&home).ok().map(|(config, _)| config);
    let site = Site {
        cwd: effective_cwd(args),
        sessions: crate::default_session_dir(args),
        fix: args.fix,
        lane_slots: config.as_ref().map(crate::lanes::lane_slots_from),
        socket: crate::shells::daemon_socket(args),
        tls_host: args.tls_host.clone(),
        home,
    };
    let findings: Vec<(&str, Finding)> = ROWS
        .iter()
        .map(|(name, check)| (*name, check(&site)))
        .collect();
    if args.json {
        let rows: Vec<serde_json::Value> = findings
            .iter()
            .map(|(name, finding)| {
                serde_json::json!({
                    "name": name,
                    "status": match finding.status { Status::Ok => "ok", Status::Fail => "fail", Status::Fixed => "fixed" },
                    "detail": finding.detail,
                })
            })
            .collect();
        println!("{}", serde_json::Value::Array(rows));
    } else {
        for (name, finding) in &findings {
            let mark = match finding.status {
                Status::Ok => "ok   ",
                Status::Fail => "FAIL ",
                Status::Fixed => "fixed",
            };
            println!("{mark} {name:<14} {}", finding.detail);
        }
    }
    i32::from(
        findings
            .iter()
            .any(|(_, finding)| finding.status == Status::Fail),
    )
}
