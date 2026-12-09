//! A daemon reached through the relay: it dials out and waits under its own rendezvous id, so
//! nothing listens on the host, and each joined connection is a pairing or a pinned client.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use tokio::net::TcpStream;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use yi_types::pairing::{PairCodeResult, PairHello};

use super::Input;
use super::client::spawn_client;
use crate::pair::{self, Pairing, Served, Side};
use crate::relay::{self, Role};

const RETRY: Duration = Duration::from_secs(2);

#[derive(Clone)]
pub(crate) struct Peers {
    pub(crate) url: String,
    pub(crate) home: PathBuf,
    pub(crate) pairing: Arc<Pairing>,
    pub(crate) next: Arc<AtomicU64>,
    pub(crate) input: mpsc::UnboundedSender<Input>,
}

impl Peers {
    pub(crate) fn start(
        options: &super::DaemonOptions,
        next: &Arc<AtomicU64>,
        input: &mpsc::UnboundedSender<Input>,
    ) -> Option<Self> {
        let peers = Self {
            url: options.relay.clone()?,
            home: options.home.clone(),
            pairing: Arc::default(),
            next: Arc::clone(next),
            input: input.clone(),
        };
        let _dialing = peers.clone().dial();
        Some(peers)
    }

    /// Waits at the relay under the host's id for as long as the daemon runs.
    pub(crate) fn dial(self) -> JoinHandle<()> {
        tokio::spawn(async move {
            let me = pair::hello().await;
            let id = match pair::keys(&self.home, Side::Daemon) {
                Ok(keys) => pair::host_rendezvous(&keys.public),
                Err(error) => return eprintln!("relay: no daemon key: {error}"),
            };
            let mut told = false;
            loop {
                match relay::join(&self.url, Role::Host, &id, None).await {
                    Ok(stream) => {
                        told = false;
                        tokio::spawn(self.clone().serve(stream, me.clone()));
                    }
                    Err(error) if !told => {
                        eprintln!("relay: {error}; retrying every {} s", RETRY.as_secs());
                        told = true;
                        tokio::time::sleep(RETRY).await;
                    }
                    Err(_) => tokio::time::sleep(RETRY).await,
                }
            }
        })
    }

    /// A fresh code once the relay answers, and a wait under its id until it is used or expires.
    async fn open_pairing(self) -> Result<PairCodeResult, String> {
        let stream = relay::connect(&self.url).await?;
        let code = self.pairing.mint()?;
        let id = pair::pairing_rendezvous(&code)?;
        tokio::spawn(async move {
            let me = pair::hello().await;
            let wait = Some(pair::CODE_LIFE);
            match relay::enter(stream, &self.url, Role::Host, &id, wait).await {
                Ok(stream) => self.serve(stream, me).await,
                Err(error) => eprintln!("relay: pairing ended: {error}"),
            }
        });
        let expires_in_secs = pair::CODE_LIFE.as_secs();
        Ok(PairCodeResult {
            code,
            expires_in_secs,
        })
    }

    async fn serve(self, stream: TcpStream, me: PairHello) {
        match pair::host(stream, &self.home, &self.pairing, &me).await {
            Ok(Served::Paired(name)) => eprintln!("relay: paired with {name}"),
            Ok(Served::Admitted(_, plain)) => {
                let client = self.next.fetch_add(1, Ordering::Relaxed).wrapping_add(1);
                let (read, write) = tokio::io::split(plain);
                spawn_client(read, write, client, self.input);
            }
            Err(why) => eprintln!("relay: refused a connection: {why}"),
        }
    }
}

impl super::Supervisor {
    /// `_yi/pair_code`: a fresh code, and a wait at the relay under the id it derives.
    pub(super) fn pair_code(&mut self, client: super::ClientId, id: Option<serde_json::Value>) {
        let Some(id) = id else { return };
        let Some(peers) = self.peers.clone() else {
            let why =
                "this daemon dials no relay; start it with `yi serve --relay`, as yi-host does";
            return self.send_client(client, super::error_frame(id, -32002, why));
        };
        let input = self.input.clone();
        tokio::spawn(async move {
            let minted = peers
                .open_pairing()
                .await
                .and_then(|result| serde_json::to_value(result).map_err(|error| error.to_string()));
            let line = match minted {
                Ok(result) => super::result_frame(id, result),
                Err(error) => super::error_frame(id, -32603, &error),
            };
            let _ = input.send(Input::Answer(client, line));
        });
    }
}
