//! A daemon reached through the relay: it dials out and waits under its own rendezvous id, so
//! nothing listens on the host, and each joined connection is a pairing or a pinned client.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use tokio::net::TcpStream;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use yi_types::acp_method::AcpUnpairParams;
use yi_types::pairing::{PairCodeResult, PairHello};

use super::client::spawn_client;
use super::{Input, Origin};
use crate::pair::{self, Pairing, Served, Side};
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
                    Ok(stream) => drop(tokio::spawn(self.clone().serve(stream, me.clone()))),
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

    /// A fresh code once the relay answers, and a wait under its id until it is used or expires.
    async fn open_pairing(self) -> Result<PairCodeResult, String> {
        let stream = relay::connect(&self.url).await?;
        let code = self.pairing.mint()?;
        let id = pair::pairing_rendezvous(&code)?;
        tokio::spawn(async move {
            let me = pair::hello().await;
            let wait = Some(pair::CODE_LIFE);
            match relay::enter(stream, &self.url, (Role::Host, Purpose::Pair), &id, wait).await {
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
            Ok(Served::Admitted(name, plain)) => {
                let client = self.next.fetch_add(1, Ordering::Relaxed).wrapping_add(1);
                let (read, write) = tokio::io::split(plain);
                spawn_client(read, write, client, Origin::Peer(name), self.input);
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

    /// `_yi/relay_status`: the state of this daemon's road through the relay, and a row per
    /// device a push was tried for; a paired device reads only its own.
    fn relay_status(&mut self, client: super::ClientId, id: Option<serde_json::Value>) {
        let Some(id) = id else { return };
        let row = self.peers.as_ref().map_or_else(
            || {
                "off; start the daemon with `yi serve --relay` to reach it from paired laptops"
                    .to_owned()
            },
            |peers| {
                peers
                    .row
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .clone()
            },
        );
        let pushes = self.pushes.rows(&self.origin(client));
        let row = std::iter::once(row)
            .chain(pushes)
            .collect::<Vec<_>>()
            .join("\n");
        self.send_client(
            client,
            super::result_frame(id, serde_json::Value::String(row)),
        );
    }

    /// `_yi/unpair`: closes every live connection of the named device; the CLI has already
    /// dropped its key, so the next connect is refused at the handshake.
    pub(super) fn unpair(
        &mut self,
        client: super::ClientId,
        id: Option<serde_json::Value>,
        frame: &serde_json::Value,
    ) {
        let Some(id) = id else { return };
        let params = crate::method::params_of(frame).clone();
        let Ok(asked) = serde_json::from_value::<AcpUnpairParams>(params) else {
            let why = "_yi/unpair needs the name of a paired device";
            return self.send_client(client, super::error_frame(id, -32602, why));
        };
        let doomed: Vec<super::ClientId> = self
            .origins
            .iter()
            .filter(|(_, origin)| matches!(origin, Origin::Peer(peer) if *peer == asked.name))
            .map(|(client, _)| *client)
            .collect();
        for gone in &doomed {
            let _ = self.input.send(Input::ClientClosed(*gone));
        }
        self.forget_push(&asked.name);
        let closed = u64::try_from(doomed.len()).unwrap_or(u64::MAX);
        self.send_client(
            client,
            super::result_frame(id, crate::method::unpair(closed)),
        );
    }

    /// The sentence a paired device is told when it asks for a verb only the host's own machine may use.
    pub(super) fn refuse_peer(
        &self,
        client: super::ClientId,
        method: &str,
        why: &str,
    ) -> Option<String> {
        let Origin::Peer(name) = self.origin(client) else {
            return None;
        };
        Some(format!(
            "{method} {why}, so it is refused for {name}, a paired device; run it from the host itself"
        ))
    }

    /// `_yi/pair_code`: a fresh code, and a wait at the relay under the id it derives.
    fn pair_code(&mut self, client: super::ClientId, id: Option<serde_json::Value>) {
        let Some(id) = id else { return };
        if let Some(refused) = self.refuse_peer(client, "_yi/pair_code", "pairs new devices") {
            return self.send_client(client, super::error_frame(id, -32002, &refused));
        }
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
