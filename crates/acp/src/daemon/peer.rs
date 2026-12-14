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
use yi_types::pairing::{PairCodeResult, PairHello, PairingCode};

use super::client::spawn_client;
use super::{Input, Origin};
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
    pub(crate) minted: Arc<tokio::sync::Notify>,
}

impl Peers {
    fn status(&self) -> String {
        let row = self
            .row
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        match self.pairing.note() {
            Some(note) => format!("{row}; pairing: {note}"),
            None => row,
        }
    }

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
            minted: Arc::default(),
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

    /// A fresh code once the relay answers, and a wait under its tag's id.
    async fn open_pairing(self) -> Result<PairCodeResult, String> {
        let first = relay::connect(&self.url).await?;
        let code = self.pairing.mint()?;
        let id = pair::pairing_rendezvous(&code)?;
        self.minted.notify_waiters();
        tokio::spawn(self.clone().wait_under(first, code.clone(), id));
        let expires_in_secs = pair::CODE_LIFE.as_secs();
        Ok(PairCodeResult {
            code,
            expires_in_secs,
        })
    }

    /// Waits under `code`'s tag until it pairs, expires or a newer code is minted, and again
    /// after any attempt, refusal or cut: a stranger who displaced it is displaced within 1 s.
    async fn wait_under(self, first: TcpStream, code: PairingCode, id: String) {
        let newer = self.minted.notified();
        tokio::pin!(newer);
        let me = pair::hello().await;
        let joined = (Role::Host, Purpose::Pair);
        let mut stream = Ok(first);
        while let Some(left) = self.pairing.left(&code) {
            let entered = match stream {
                Ok(stream) => tokio::select! {
                    entered = relay::enter(stream, &self.url, joined, &id, Some(left)) => entered,
                    () = &mut newer => break,
                },
                Err(error) => Err(error),
            };
            match entered {
                Ok(peer) => self.clone().serve(peer, me.clone(), Some(&code)).await,
                Err(error) => {
                    eprintln!("relay: pairing wait ended: {error}; waiting again");
                    tokio::time::sleep(RETRY_FIRST).await;
                }
            }
            stream = relay::connect(&self.url).await;
        }
    }

    async fn serve(self, stream: TcpStream, me: PairHello, code: Option<&PairingCode>) {
        let slot = code.map_or(Slot::Connect, |code| Slot::Pair(&self.pairing, code));
        match pair::host(stream, &self.home, slot, &me).await {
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
            Peers::status,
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

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    async fn relayed(name: &str) -> Result<Peers, Box<dyn std::error::Error>> {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let url = listener.local_addr()?.to_string();
        drop(tokio::spawn(relay::serve(listener, relay::LIMITS)));
        let home = std::env::temp_dir().join(format!("yi-peer-{name}-{}", std::process::id()));
        Ok(Peers {
            row: Arc::default(),
            url,
            home,
            pairing: Arc::default(),
            next: Arc::default(),
            input: mpsc::unbounded_channel().0,
            minted: Arc::default(),
        })
    }

    async fn knock(peers: &Peers, code: &PairingCode) -> Result<TcpStream, String> {
        let id = pair::pairing_rendezvous(code)?;
        let peer = (Role::Peer, Purpose::Pair);
        relay::join(&peers.url, peer, &id, Some(Duration::from_secs(2))).await
    }

    /// Dies when a code's wait at the relay outlives the code: a re-wait asked for the whole ten
    /// minutes, so the last one stood up to ten minutes past the code's end.
    #[tokio::test]
    async fn a_codes_wait_ends_with_the_codes_life() -> TestResult {
        let peers = relayed("life").await?;
        let code = PairingCode::parse("7K4M-2P9Q")?;
        let minted = Instant::now()
            .checked_sub(pair::CODE_LIFE - Duration::from_millis(300))
            .ok_or("clock too young")?;
        peers.pairing.open(code.clone(), minted);
        let first = relay::connect(&peers.url).await?;
        let id = pair::pairing_rendezvous(&code)?;
        let waiting = tokio::spawn(peers.clone().wait_under(first, code.clone(), id));
        tokio::time::sleep(Duration::from_millis(1600)).await;
        let late = knock(&peers, &code)
            .await
            .err()
            .ok_or("a peer reached an expired code's wait")?;
        assert!(late.ends_with("no host is waiting under this id"), "{late}");
        assert!(waiting.is_finished(), "the wait outlived its code");
        Ok(())
    }

    /// Dies when a second `yi daemon pair` leaves the first code's wait standing beside the new.
    #[tokio::test]
    async fn a_newer_code_ends_the_older_codes_wait() -> TestResult {
        let peers = relayed("newer").await?;
        let old = peers.clone().open_pairing().await?.code;
        tokio::time::sleep(Duration::from_millis(500)).await;
        let new = peers.clone().open_pairing().await?.code;
        tokio::time::sleep(Duration::from_millis(500)).await;
        let gone = knock(&peers, &old)
            .await
            .err()
            .ok_or("the older code still waited")?;
        assert!(gone.ends_with("no host is waiting under this id"), "{gone}");
        assert!(
            knock(&peers, &new).await.is_ok(),
            "the newer code is not waiting"
        );
        Ok(())
    }

    /// Dies when `yi daemon status` loses the note that wrong tries spent the live code.
    #[tokio::test]
    async fn the_status_row_says_when_wrong_tries_spent_the_code() -> TestResult {
        let peers = relayed("spent").await?;
        let code = peers.clone().open_pairing().await?.code;
        let shown = code.as_str();
        let last = if shown.ends_with('Z') { "Y" } else { "Z" };
        let cut = shown
            .get(..shown.len().saturating_sub(1))
            .ok_or("a short code")?;
        let wrong = PairingCode::parse(&format!("{cut}{last}"))?;
        let laptop = std::env::temp_dir().join(format!("yi-peer-spent-{}", std::process::id()));
        for _ in 0..pair::CODE_ATTEMPTS {
            tokio::time::sleep(Duration::from_millis(300)).await;
            let stream = knock(&peers, &wrong).await?;
            let missed = pair::pair(stream, &laptop, &wrong, &pair::hello().await).await;
            assert!(missed.is_err(), "a wrong secret paired");
        }
        let row = peers.status();
        assert!(
            row.ends_with(&format!("; pairing: {}", pair::SPENT)),
            "{row}"
        );
        Ok(())
    }

    /// Dies when a stranger who takes a code's relay id as host keeps it: the daemon's next wait
    /// must displace it, and the right code then pairs.
    #[tokio::test]
    async fn a_squatting_host_is_displaced_by_the_daemons_next_wait() -> TestResult {
        let peers = relayed("squat").await?;
        let code = peers.clone().open_pairing().await?.code;
        tokio::time::sleep(Duration::from_millis(300)).await;
        let id = pair::pairing_rendezvous(&code)?;
        let host = (Role::Host, Purpose::Pair);
        let squat = relay::join(&peers.url, host, &id, Some(Duration::from_secs(10))).await;
        let displaced = squat.err().ok_or("a peer joined the squatter")?;
        assert!(
            displaced.ends_with("another host took this id"),
            "{displaced}"
        );
        let laptop = std::env::temp_dir().join(format!("yi-peer-laptop-{}", std::process::id()));
        let stream = knock(&peers, &code).await?;
        let paired = pair::pair(stream, &laptop, &code, &pair::hello().await).await;
        assert!(paired.is_ok(), "{:?}", paired.err());
        Ok(())
    }
}
