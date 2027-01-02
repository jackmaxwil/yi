//! `yi host pair|forget|connect` on the laptop and `yi daemon pair|unpair` on the host: pairing by
//! a square code's link or a typed code, then connections between pinned keys through the relay.

use std::time::Duration;

use yi_acp::pair::{self, Side};
use yi_acp::relay::{self, Purpose, Role};
use yi_types::acp_method::{AcpUnpairParams, AcpUnpairResult};
use yi_types::pairing::{
    LINK_PREFIX, NoiseKey, PairCodeResult, PairLink, PairSquareResult, PairingCode,
};

use crate::Args;

/// How long `yi host pair` waits for the relay to join it to a host that has not yet dialed.
const FIND: Duration = Duration::from_secs(30);

pub(crate) fn relay_config() -> yi_types::config::RelayConfig {
    crate::config().relay.clone().unwrap_or_default()
}

pub(crate) fn relay_url() -> String {
    let url = relay_config().url;
    url.unwrap_or_else(|| relay::DEFAULT.to_owned())
}

/// The server's own row, then why the relay this machine keeps answers no other device.
fn status(row: String) -> String {
    let row = format!("relay: {row}");
    match relay_config()
        .listen
        .map(|listen| block_on(async { relay::answers(&listen).await }))
    {
        Some(Err(why)) => format!("{row}\nrelay: {why}"),
        _ => row,
    }
}

fn words(args: &Args) -> Vec<&str> {
    args.prompt.split_whitespace().collect()
}

fn block_on<T>(work: impl std::future::Future<Output = Result<T, String>>) -> Result<T, String> {
    let runtime = crate::current_thread().map_err(|_| "no async runtime".to_owned())?;
    let done = runtime.block_on(work);
    // Incident: `yi host connect` outlived the host, its drop waiting on a read of stdin.
    runtime.shutdown_background();
    done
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
        ["pair"] => report(typed().and_then(|(code, relay)| pair_with(&code, &relay))),
        ["pair", link] if link.starts_with(LINK_PREFIX) => report(Err(
            "a link carries its pairing secret, and every process here can read argv; run \
             `yi host pair` and paste the link at its prompt"
                .to_owned(),
        )),
        ["pair", code] => report(
            PairingCode::parse(code)
                .map_err(|error| error.to_string())
                .and_then(|code| pair_with(&code, &relay_url())),
        ),
        ["forget", name] => report(forget(name)),
        ["connect", name] => report(connect(name)),
        ["file", "--for", target] => report(crate::update::host_file::file_for(target)),
        _ => {
            eprintln!(
                "usage: yi host pair [code] | yi host forget <name> | yi host connect <name> | yi host file --for <target>"
            );
            2
        }
    }
}

pub fn run_daemon(args: &Args) -> i32 {
    match words(args).as_slice() {
        ["pair"] => report(show_square(args)),
        ["pair", "code"] => report(show_code(args)),
        ["status"] => report(relay_row(&super::daemon_socket(args)).map(status)),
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
            eprintln!("usage: yi daemon pair [code] | yi daemon status | yi daemon unpair <name>");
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
        tokio::select! {
            ended = relay::serve(listener, limits) => {
                ended.map_err(|error| format!("the relay stopped: {error}"))?;
            }
            () = relay::orphaned() => {}
        }
        Ok(String::new())
    }))
}

/// A typed code, or a square code's link, read at the prompt; a link brings its own relay.
fn typed() -> Result<(PairingCode, String), String> {
    use std::io::Write;
    print!("Pairing code or link: ");
    let _ = std::io::stdout().flush();
    let mut typed = String::new();
    std::io::stdin()
        .read_line(&mut typed)
        .map_err(|error| error.to_string())?;
    let typed = typed.trim();
    if typed.starts_with(LINK_PREFIX) {
        let link = PairLink::parse(typed).map_err(|error| error.to_string())?;
        return Ok((link.code, link.relay));
    }
    let code = PairingCode::parse(typed).map_err(|error| error.to_string())?;
    Ok((code, relay_url()))
}

fn pair_with(code: &PairingCode, url: &str) -> Result<String, String> {
    let (host, key) = block_on(async {
        let id = pair::pairing_rendezvous(code)?;
        let stream = relay::join(url, (Role::Peer, Purpose::Pair), &id, FIND)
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
            FIND,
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

/// A square code for a phone's camera, and its link for a laptop's `yi host pair`.
fn show_square(args: &Args) -> Result<String, String> {
    let socket = super::daemon_socket(args);
    let request = r#"{"jsonrpc":"2.0","id":1,"method":"_yi/pair_code","params":{"square":true}}"#;
    let answer = crate::worker::ask(&socket, request, Duration::from_secs(20))?;
    let minted: PairSquareResult =
        serde_json::from_value(answer).map_err(|error| error.to_string())?;
    let _ = pair::keys(crate::home(), Side::Daemon)?;
    use std::io::IsTerminal;
    let stdout = std::io::stdout();
    let square = match stdout.is_terminal() {
        true => fitted(
            &minted.rows,
            rustix::termios::tcgetwinsize(&stdout)
                .ok()
                .map(|size| size.ws_col),
        ),
        false => String::new(),
    };
    let minutes = minted.expires_in_secs / 60;
    // Incident: the square came first, and in a 24-row terminal the lines under it scrolled its
    // top off the screen, so no phone could read it; it is printed last.
    Ok(format!(
        "Point a phone's camera at the square, or run `yi host pair` on a laptop and paste:\n  {}\n\
         Pairs once, within {minutes} minutes. A code to read out instead: yi daemon pair code\n{}",
        minted.link,
        square.trim_end()
    ))
}

/// The light modules round the square a camera needs to find its edge.
const QUIET: usize = 2;

/// The square, or why this terminal cannot show it: a narrower one wraps every row of it.
fn fitted(rows: &[String], columns: Option<u16>) -> String {
    let needs = rows.len().saturating_add(2 * QUIET);
    match columns.map(usize::from) {
        Some(has) if has < needs => format!(
            "This terminal is {has} columns; the square needs {needs}. Widen it and run \
             `yi daemon pair` again, or read a code out: yi daemon pair code"
        ),
        _ => draw(rows),
    }
}

/// Two modules a character, the upper half block in the top one's colour over the bottom one's,
/// in the 256-colour palette's fixed black and white: a light and a dark theme draw one square.
fn draw(rows: &[String]) -> String {
    let side = rows.len() + 2 * QUIET;
    let dark = |x: usize, y: usize| {
        let (x, y) = (x.checked_sub(QUIET), y.checked_sub(QUIET));
        let row = y.and_then(|y| rows.get(y));
        x.zip(row)
            .and_then(|(x, row)| row.as_bytes().get(x).copied())
            == Some(b'1')
    };
    let ink = |dark: bool| if dark { 16 } else { 231 };
    let mut out = String::new();
    for y in (0..side).step_by(2) {
        let mut last = None;
        for x in 0..side {
            let pair = (dark(x, y), dark(x, y + 1));
            if last != Some(pair) {
                out.push_str(&format!(
                    "\x1b[38;5;{}m\x1b[48;5;{}m",
                    ink(pair.0),
                    ink(pair.1)
                ));
                last = Some(pair);
            }
            out.push('▀');
        }
        out.push_str("\x1b[0m\n");
    }
    out
}

fn show_code(args: &Args) -> Result<String, String> {
    code_at(&super::daemon_socket(args))
}

/// The daemon's one-line relay state, as `yi daemon status` prints it after `relay: `.
pub(crate) fn relay_row(socket: &std::path::Path) -> Result<String, String> {
    let row = crate::worker::ask(socket, STATUS, Duration::from_secs(5))?;
    Ok(row.as_str().unwrap_or_default().to_owned())
}

/// A fresh typed pairing code from the daemon at `socket`, with the line to run on the laptop.
pub(crate) fn code_at(socket: &std::path::Path) -> Result<String, String> {
    let request = r#"{"jsonrpc":"2.0","id":1,"method":"_yi/pair_code"}"#;
    let answer = crate::worker::ask(socket, request, Duration::from_secs(20))?;
    let minted: PairCodeResult =
        serde_json::from_value(answer).map_err(|error| error.to_string())?;
    let minutes = minted.expires_in_secs / 60;
    let _ = pair::keys(crate::home(), Side::Daemon)?;
    Ok(format!(
        "Pairing code:  {}     (expires in {minutes} minutes)\nOn your Mac, run:  yi host pair",
        minted.code
    ))
}

#[cfg(test)]
mod tests {
    /// Dies when the drawing loses a module, an odd last row, or the light margin, or swaps the
    /// colours: read back cell by cell, it must be the rows inside two light modules.
    #[test]
    fn the_drawn_square_reads_back_as_its_rows_in_a_light_margin() -> Result<(), String> {
        let rows = vec!["101".to_owned(), "010".to_owned(), "111".to_owned()];
        let drawn = super::draw(&rows);
        let mut read: Vec<String> = Vec::new();
        for line in drawn.lines() {
            let (mut top, mut bottom, mut ink) = (String::new(), String::new(), ('0', '0'));
            for cell in line.split('▀').filter(|cell| !cell.contains("[0m")) {
                let colour = |at: &str| match cell.split(at).nth(1).and_then(|c| c.get(..3)) {
                    Some("16m") => Some('1'),
                    Some("231") => Some('0'),
                    _ => None,
                };
                ink = (
                    colour("38;5;").unwrap_or(ink.0),
                    colour("48;5;").unwrap_or(ink.1),
                );
                top.push(ink.0);
                bottom.push(ink.1);
            }
            read.extend([top, bottom]);
        }
        let margin = "0".repeat(7);
        let mut want = vec![margin.clone(), margin.clone()];
        want.extend(rows.iter().map(|row| format!("00{row}00")));
        want.extend([margin.clone(), margin.clone(), margin]);
        assert_eq!(read, want, "{drawn:?}");
        Ok(())
    }

    /// Dies when a terminal narrower than the square gets the square, whose every row it wraps
    /// into a picture no camera reads, instead of the reason and the typed code's command.
    #[test]
    fn a_terminal_narrower_than_the_square_is_told_so_and_one_as_wide_draws_it() {
        let rows = vec!["101".to_owned(), "010".to_owned(), "111".to_owned()];
        let told = super::fitted(&rows, Some(6));
        assert_eq!(
            told,
            "This terminal is 6 columns; the square needs 7. Widen it and run `yi daemon pair` \
             again, or read a code out: yi daemon pair code"
        );
        assert_eq!(super::fitted(&rows, Some(7)), super::draw(&rows));
    }
}
