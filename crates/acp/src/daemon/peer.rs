//! A daemon reached through the relay: it dials out and waits under its own rendezvous id, so
//! nothing listens on the host, and each joined connection is a pairing or a pinned client.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use tokio::net::TcpStream;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use yi_types::pairing::{PairCodeResult, PairHello, PairingCode};

use super::Input;
use super::client::spawn_client;
use crate::pair::{self, Pairing, Served, Side, Slot};
use crate::relay::{self, Purpose, Role};

const RETRY_FIRST: Duration = Duration::from_secs(1);
const RETRY_MAX: Duration = Duration::from_secs(60);

#[derive(Clone)]
pub(crate) struct Peers {
    pub(crate) url: String,
    pub(crate) home: PathBuf,
    pub(crate) pairing: Arc<Pairing>,
    pub(crate) next: Arc<AtomicU64>,
    pub(crate) input: mpsc::UnboundedSender<Input>,
    pub(crate) row: Arc<Mutex<String>>,
}

impl Peers {
    pub(crate) fn start(
        options: &super::DaemonOptions,
        next: &Arc<AtomicU64>,
        input: &mpsc::UnboundedSender<Input>,
    ) -> Option<Self> {
        let url = options.relay.clone()?;
        let peers = Self {
            row: Arc::new(Mutex::new(format!("connecting to {url}"))),
            url,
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
            let (mut retry, mut told) = (RETRY_FIRST, String::new());
            loop {
                let joined = match relay::connect(&self.url).await {
                    Ok(stream) => {
                        retry = RETRY_FIRST;
                        self.say(format!("waiting at {} for paired laptops", self.url));
                        let joined = (Role::Host, Purpose::Connect);
                        relay::enter(stream, &self.url, joined, &id, None).await
                    }
                    Err(error) => Err(error),
                };
                match joined {
                    Ok(stream) => drop(tokio::spawn(self.clone().serve(stream, me.clone(), None))),
                    Err(error) => {
                        let row = format!("{error}; trying again in {} s", retry.as_secs());
                        if error != told {
                            eprintln!("relay: {row}");
                            told = error;
                        }
                        self.say(row);
                        tokio::time::sleep(retry).await;
                        retry = retry.saturating_mul(2).min(RETRY_MAX);
                    }
                }
            }
        })
    }

    fn say(&self, row: String) {
        *self.row.lock().unwrap_or_else(PoisonError::into_inner) = row;
    }

    /// A fresh code once the relay answers, and a wait under its tag's id until it pairs or
    /// expires: after a pairing attempt, a refusal or a cut alike, it waits again.
    async fn open_pairing(self) -> Result<PairCodeResult, String> {
        let first = relay::connect(&self.url).await?;
        let code = self.pairing.mint()?;
        let id = pair::pairing_rendezvous(&code)?;
        let kept = code.clone();
        tokio::spawn(async move {
            let me = pair::hello().await;
            let (wait, joined) = (Some(pair::CODE_LIFE), (Role::Host, Purpose::Pair));
            let mut stream = Ok(first);
            while self.pairing.waits(&kept) {
                let entered = match stream {
                    Ok(stream) => relay::enter(stream, &self.url, joined, &id, wait).await,
                    Err(error) => Err(error),
                };
                match entered {
                    Ok(peer) => self.clone().serve(peer, me.clone(), Some(&kept)).await,
                    Err(error) => {
                        eprintln!("relay: pairing wait ended: {error}; waiting again");
                        tokio::time::sleep(RETRY_FIRST).await;
                    }
                }
                stream = relay::connect(&self.url).await;
            }
        });
        let expires_in_secs = pair::CODE_LIFE.as_secs();
        Ok(PairCodeResult {
            code,
            expires_in_secs,
        })
    }

    async fn serve(self, stream: TcpStream, me: PairHello, code: Option<&PairingCode>) {
        let slot = code.map_or(Slot::Connect, |code| Slot::Pair(&self.pairing, code));
        match pair::host(stream, &self.home, slot, &me).await {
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
    pub(super) fn relay_request(
        &mut self,
        client: super::ClientId,
        id: Option<serde_json::Value>,
        method: &str,
    ) {
        match method {
            "_yi/pair_code" => self.pair_code(client, id),
            _ => self.relay_status(client, id),
        }
    }

    /// `_yi/relay_status`: the one-line state of this daemon's road through the relay.
    fn relay_status(&mut self, client: super::ClientId, id: Option<serde_json::Value>) {
        let Some(id) = id else { return };
        let row = self.peers.as_ref().map_or_else(
            || {
                "off; start the daemon with `yi serve --relay` to reach it from paired laptops"
                    .to_owned()
            },
            |peers| {
                let row = peers
                    .row
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .clone();
                match peers.pairing.note() {
                    Some(note) => format!("{row}; pairing: {note}"),
                    None => row,
                }
            },
        );
        self.send_client(
            client,
            super::result_frame(id, serde_json::Value::String(row)),
        );
    }

    /// `_yi/pair_code`: a fresh code, and a wait at the relay under the id it derives.
    fn pair_code(&mut self, client: super::ClientId, id: Option<serde_json::Value>) {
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
