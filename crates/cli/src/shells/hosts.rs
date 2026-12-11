//! `yi host pair|forget|connect` on the laptop and `yi daemon pair|unpair` on the host: pairing by
//! a typed code, then connections between pinned keys through the relay.

use std::time::Duration;

use yi_acp::pair::{self, Side};
use yi_acp::relay::{self, Purpose, Role};
use yi_types::acp_method::{AcpUnpairParams, AcpUnpairResult};
use yi_types::pairing::{NoiseKey, PairCodeResult, PairingCode};

use crate::Args;

/// How long `yi host pair` waits for the relay to join it to a host that has not yet dialed.
const FIND: Duration = Duration::from_secs(30);

pub(crate) fn relay_url() -> String {
    let config = crate::config();
    let url = config.relay.as_ref().and_then(|relay| relay.url.clone());
    url.unwrap_or_else(|| relay::DEFAULT.to_owned())
}

fn words(args: &Args) -> Vec<&str> {
    args.prompt.split_whitespace().collect()
}

fn block_on<T>(work: impl std::future::Future<Output = Result<T, String>>) -> Result<T, String> {
    let runtime = crate::current_thread().map_err(|_| "no async runtime".to_owned())?;
    runtime.block_on(work)
}

fn report(done: Result<String, String>) -> i32 {
    match done {
        Ok(said) => {
            println!("{said}");
            0
        }
        Err(error) => {
            eprintln!("error: {error}");
            1
        }
    }
}

pub fn run_host(args: &Args) -> i32 {
    match words(args).as_slice() {
        ["pair"] => report(typed_code().and_then(|code| pair_with(&code))),
        ["pair", code] => report(
            PairingCode::parse(code)
                .map_err(|error| error.to_string())
                .and_then(|code| pair_with(&code)),
        ),
        ["forget", name] => report(forget(name)),
        ["connect", name] => report(connect(name)),
        _ => {
            eprintln!(
                "usage: yi host pair [code] | yi host forget <name> | yi host connect <name>"
            );
            2
        }
    }
}

pub fn run_daemon(args: &Args) -> i32 {
    match words(args).as_slice() {
        ["pair"] => report(show_code(args)),
        ["status"] => report(
            crate::worker::ask(&super::daemon_socket(args), STATUS, Duration::from_secs(5))
                .map(|row| format!("relay: {}", row.as_str().unwrap_or_default())),
        ),
        ["unpair", name] => report(match pair::unpair(crate::home(), name) {
            Ok(true) => Ok(format!(
                "unpaired {name}; it can no longer connect to this daemon{}",
                close_live(args, name)
            )),
            Ok(false) => Err(format!(
                "no client named {name} is paired with this daemon{}",
                close_live(args, name)
            )),
            Err(error) => Err(error),
        }),
        _ => {
            eprintln!("usage: yi daemon pair | yi daemon status | yi daemon unpair <name>");
            2
        }
    }
}

/// Asks a running daemon to cut the device's open connections; no daemon means none are open.
fn close_live(args: &Args, name: &str) -> String {
    let params = AcpUnpairParams {
        name: name.to_owned(),
        extra: Default::default(),
    };
    let line =
        serde_json::json!({"jsonrpc": "2.0", "id": 1, "method": "_yi/unpair", "params": params});
    let socket = super::daemon_socket(args);
    match crate::worker::ask(&socket, &line.to_string(), Duration::from_secs(5)) {
        Ok(answer) => format!(
            "; closed {} open connection(s)",
            serde_json::from_value::<AcpUnpairResult>(answer).map_or(0, |result| result.closed)
        ),
        Err(why) => format!("; no daemon answered ({why}), so no live connection was cut"),
    }
}

const STATUS: &str = r#"{"jsonrpc":"2.0","id":1,"method":"_yi/relay_status"}"#;

pub fn run_relay(args: &Args) -> i32 {
    let address = match words(args).as_slice() {
        [] => relay::LISTEN,
        [address] => *address,
        _ => {
            eprintln!("usage: yi relay [address:port]");
            return 2;
        }
    };
    report(block_on(async {
        let listener = tokio::net::TcpListener::bind(address)
            .await
            .map_err(|error| format!("cannot listen on {address}: {error}"))?;
        let at = listener.local_addr().map_err(|error| error.to_string())?;
        let limits = relay::LIMITS;
        eprintln!(
            "relay: listening on {at}; limits per_address {}, idle {} s, pairing_bytes {}",
            limits.per_address,
            limits.idle.as_secs(),
            limits.pairing_bytes
        );
        relay::serve(listener, limits)
            .await
            .map(|()| String::new())
            .map_err(|error| format!("the relay stopped: {error}"))
    }))
}

fn typed_code() -> Result<PairingCode, String> {
    use std::io::Write;
    print!("Pairing code: ");
    let _ = std::io::stdout().flush();
    let mut typed = String::new();
    std::io::stdin()
        .read_line(&mut typed)
        .map_err(|error| error.to_string())?;
    PairingCode::parse(&typed).map_err(|error| error.to_string())
}

fn pair_with(code: &PairingCode) -> Result<String, String> {
    let url = relay_url();
    let (host, key) = block_on(async {
        let id = pair::pairing_rendezvous(code)?;
        let stream = relay::join(&url, (Role::Peer, Purpose::Pair), &id, Some(FIND))
            .await
            .map_err(|error| {
                format!(
                    "{error}; check the code, or run `yi daemon pair` on the host for a new one"
                )
            })?;
        pair::pair(stream, crate::home(), code, &pair::hello().await).await
    })?;
    let edit = (
        vec!["hosts", host.name.as_str(), "noiseKey"],
        serde_json::Value::String(key.hex()),
    );
    yi_runtime::settings::write(crate::home(), &[edit])?;
    Ok(format!(
        "Paired with {} ({}, {}). Added as host \"{}\".",
        host.name, host.os, host.arch, host.name
    ))
}

fn forget(name: &str) -> Result<String, String> {
    let known = crate::config()
        .hosts
        .as_ref()
        .and_then(|hosts| hosts.get(name).cloned());
    if known.and_then(|host| host.noise_key).is_none() {
        return Err(format!("no paired host is named {name}"));
    }
    let edit = (vec!["hosts", name, "noiseKey"], serde_json::Value::Null);
    yi_runtime::settings::write(crate::home(), &[edit])?;
    Ok(format!(
        "forgot {name}; this laptop no longer connects to it"
    ))
}

fn host_key(name: &str) -> Result<NoiseKey, String> {
    let hosts = crate::config().hosts.clone().unwrap_or_default();
    let host = hosts
        .get(name)
        .ok_or_else(|| format!("no host is named {name}; pair with it first: yi host pair"))?;
    host.noise_key
        .ok_or_else(|| format!("{name} is not paired; pair with it first: yi host pair"))
}

/// Carries stdin and stdout to the host's daemon, as `ssh <host> yi attach` does over ssh.
fn connect(name: &str) -> Result<String, String> {
    let key = host_key(name)?;
    let url = relay_url();
    block_on(async {
        let stream = relay::join(
            &url,
            (Role::Peer, Purpose::Connect),
            &pair::host_rendezvous(&key),
            Some(FIND),
        )
        .await
        .map_err(|error| format!("{error}; is the daemon on {name} running with --relay?"))?;
        let plain = pair::connect(stream, crate::home(), &key).await?;
        let (mut from_host, mut to_host) = tokio::io::split(plain);
        let up = tokio::spawn(async move {
            let _ = pump(&mut tokio::io::stdin(), &mut to_host).await;
            let _ = tokio::io::AsyncWriteExt::shutdown(&mut to_host).await;
        });
        let _ = pump(&mut from_host, &mut tokio::io::stdout()).await;
        up.abort();
        Ok(String::new())
    })
    .map(|_| String::new())
}

/// Incident: a copy between a pipe and a socket held short replies back on the forge's Linux
/// runner until more bytes came, so each chunk is written and flushed as it arrives.
async fn pump(
    from: &mut (impl tokio::io::AsyncRead + Unpin),
    to: &mut (impl tokio::io::AsyncWrite + Unpin),
) -> std::io::Result<()> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut chunk = vec![0u8; 64 * 1024];
    loop {
        let read = from.read(&mut chunk).await?;
        let Some(bytes) = chunk.get(..read).filter(|bytes| !bytes.is_empty()) else {
            return Ok(());
        };
        to.write_all(bytes).await?;
        to.flush().await?;
    }
}

fn show_code(args: &Args) -> Result<String, String> {
    let socket = super::daemon_socket(args);
    let request = r#"{"jsonrpc":"2.0","id":1,"method":"_yi/pair_code"}"#;
    let answer = crate::worker::ask(&socket, request, Duration::from_secs(20))?;
    let minted: PairCodeResult =
        serde_json::from_value(answer).map_err(|error| error.to_string())?;
    let minutes = minted.expires_in_secs / 60;
    let _ = pair::keys(crate::home(), Side::Daemon)?;
    Ok(format!(
        "Pairing code:  {}     (expires in {minutes} minutes)\nOn your Mac, run:  yi host pair",
        minted.code
    ))
}
