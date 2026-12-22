//! A server's own `yi relay`: a child started from the installed file, and started again from the
//! new one when an update replaces it, so it never waits for the server's sessions to finish.

use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::time::Duration;

use tokio::io::AsyncWriteExt;
use tokio::process::Command;
use tokio::time::{Instant, sleep, timeout};
use yi_runtime::image::{boot, stamp};
use yi_types::pairing_wire::{JOIN_PURPOSE_CONNECT, JOIN_ROLE_PEER, join_line};

use super::{connect, read_line};

const LOOK: Duration = Duration::from_secs(1);
const RETRY_MAX: Duration = Duration::from_secs(60);
/// Under the relay's own ten seconds for a join line, so a held line is never read as an answer.
const ANSWER: Duration = Duration::from_secs(9);

/// Keeps a relay at `listen` for as long as the server runs; another program on the port, such as
/// a relay a person started, keeps it, and this one takes over once it is free.
pub(crate) fn keep(listen: String) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let path = &boot().path;
        let mut retry = LOOK;
        loop {
            let (file, since) = (stamp(path), Instant::now());
            let child = Command::new(path)
                .args(["relay", &listen])
                .env(yi_types::SERVED_WORKER_VAR, std::process::id().to_string())
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .kill_on_drop(true)
                .spawn();
            match child {
                Ok(mut child) => loop {
                    if timeout(LOOK, child.wait()).await.is_ok() {
                        break;
                    }
                    let now = stamp(path);
                    if now.is_some() && now != file {
                        let _killed = child.kill().await;
                        break;
                    }
                },
                Err(error) => eprintln!("relay: {}: {error}", path.display()),
            }
            if since.elapsed() > RETRY_MAX || stamp(path) != file {
                retry = LOOK;
            }
            sleep(retry).await;
            retry = retry.saturating_mul(2).min(RETRY_MAX);
        }
    })
}

/// Returns once the server that keeps this relay is gone; never, for one a person started.
pub async fn orphaned() {
    if !crate::daemon::served_worker() {
        return std::future::pending().await;
    }
    while crate::daemon::served_worker() {
        sleep(LOOK).await;
    }
}

/// Asks the relay at `listen` as another device does. Incident: a firewall took a phone's
/// connections and dropped their bytes, while this machine's loopback line went on answering.
pub async fn answers(listen: &str) -> Result<(), String> {
    let mut at: SocketAddr = (listen.parse())
        .map_err(|error| format!("`relay.listen` is no address:port: {listen}: {error}"))?;
    if at.ip().is_unspecified() {
        let Some(own) = own_address() else {
            return Ok(());
        };
        at.set_ip(own);
    }
    let url = at.to_string();
    let mut stream = connect(&url).await?;
    let line = join_line(JOIN_ROLE_PEER, JOIN_PURPOSE_CONNECT, "0");
    let _sent = stream.write_all(line.as_bytes()).await;
    match timeout(ANSWER, read_line(&mut stream)).await {
        Ok(Ok(_)) => Ok(()),
        Ok(Err(_)) | Err(_) => Err(format!(
            "no answer at {url}, where a phone or laptop asks; let {} through this machine's firewall",
            boot().path.display()
        )),
    }
}

/// The address other machines reach this one at. A UDP connect only picks a route: it sends nothing.
fn own_address() -> Option<std::net::IpAddr> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
    socket.connect((Ipv4Addr::new(192, 0, 2, 1), 9)).ok()?;
    Some(socket.local_addr().ok()?.ip())
}

#[cfg(test)]
mod tests {
    use super::answers;
    use crate::relay::{LIMITS, serve};
    use tokio::net::TcpListener;

    /// Dies when a relay whose connections open and then hold every byte is called reachable.
    #[tokio::test]
    async fn a_relay_that_takes_a_connection_and_never_answers_is_not_called_reachable()
    -> Result<(), Box<dyn std::error::Error>> {
        let held = TcpListener::bind("127.0.0.1:0").await?;
        let at = held.local_addr()?.to_string();
        let why = answers(&at)
            .await
            .err()
            .ok_or("a held line was an answer")?;
        assert!(why.starts_with(&format!("no answer at {at}")), "{why}");
        let relay = TcpListener::bind("127.0.0.1:0").await?;
        let at = relay.local_addr()?.to_string();
        let _relay = tokio::spawn(serve(relay, LIMITS));
        assert_eq!(answers(&at).await, Ok(()));
        Ok(())
    }
}
