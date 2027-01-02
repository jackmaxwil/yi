//! A daemon reached through the relay: it dials out and waits under its own rendezvous id, so
//! nothing listens on the host, and each joined connection is a pairing or a pinned client.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use tokio::net::TcpStream;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio::time::Instant;
use yi_types::acp_method::AcpUnpairParams;
use yi_types::pairing::{
    LINK_NAME_MAX, PAIR_CODE_ENDED, PairCodeParams, PairCodeResult, PairHello, PairLink,
    PairSquareResult, PairingCode,
};

use super::client::spawn_client;
use super::{Input, Origin};
use crate::pair::{self, Pairing, Served, Side, Slot};
use crate::relay::{self, Purpose, Role};

const RETRY_FIRST: Duration = Duration::from_secs(1);
const RETRY_MAX: Duration = Duration::from_secs(60);

/// The client that asked for a code, and its request's id, which the end notice names.
type Asker = (super::ClientId, serde_json::Value);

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
        let relay::Waits { url, listen } = options.relay.clone()?;
        let _kept = listen.map(relay::keep);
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
                let dialed = Instant::now();
                let joined = match relay::connect(&self.url).await {
                    Ok(stream) => {
                        self.say(format!("waiting at {} for paired laptops", self.url));
                        let joined = (Role::Host, Purpose::Connect);
                        relay::enter(stream, &self.url, joined, &id, relay::WAIT).await
                    }
                    Err(error) => Err(error),
                };
                match joined {
                    Ok(stream) => {
                        retry = RETRY_FIRST;
                        drop(tokio::spawn(self.clone().serve(stream, me.clone(), None)));
                    }
                    Err(error) => {
                        // Incident: a relay that connected and then refused was dialed each second.
                        if dialed.elapsed() >= RETRY_MAX {
                            retry = RETRY_FIRST;
                        }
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

    /// A fresh code once the relay answers, and a wait under its id: a typed code, or with
    /// `square` a square code's secret, its link and the rows that draw it.
    async fn open_pairing(
        self,
        square: bool,
        asker: Option<Asker>,
    ) -> Result<serde_json::Value, String> {
        let name: String = pair::hello()
            .await
            .name
            .chars()
            .take(LINK_NAME_MAX)
            .collect();
        let link = |code| PairLink {
            code,
            relay: self.url.clone(),
            host: name.clone(),
        };
        // Invariant: a square is drawn only round a link a phone's parser takes back and that
        // fits a square; any code gives a link of the same length.
        let probe = link(PairingCode::square([0; 16])).to_string();
        if square {
            PairLink::parse(&probe).map_err(|why| {
                format!("this host's square code would hold a link a phone refuses: {why}")
            })?;
            pair::square::rows(&probe)?;
        }
        let first = relay::connect(&self.url).await?;
        let expires_in_secs = pair::CODE_LIFE.as_secs();
        let (code, answer) = if square {
            let code = self.pairing.mint_square()?;
            let link = link(code.clone());
            let rows = pair::square::rows(&link.to_string())?;
            let answer = PairSquareResult {
                link,
                rows,
                expires_in_secs,
            };
            (code, serde_json::to_value(answer))
        } else {
            let code = self.pairing.mint()?;
            let answer = PairCodeResult {
                code: code.clone(),
                expires_in_secs,
            };
            (code, serde_json::to_value(answer))
        };
        let answer = answer.map_err(|error| error.to_string())?;
        let id = pair::pairing_rendezvous(&code)?;
        self.minted.notify_waiters();
        tokio::spawn(self.clone().wait_under(first, code, id, asker));
        Ok(answer)
    }

    /// Waits under `code`'s tag until it pairs, expires or a newer code is minted, and again
    /// after any attempt, refusal or cut: a stranger who displaced it is displaced within 1 s.
    async fn wait_under(
        self,
        first: TcpStream,
        code: PairingCode,
        id: String,
        asker: Option<Asker>,
    ) {
        let newer = self.minted.notified();
        tokio::pin!(newer);
        let me = pair::hello().await;
        let joined = (Role::Host, Purpose::Pair);
        let mut stream = Ok(first);
        while let Some(left) = self.pairing.left(&code) {
            let entered = match stream {
                Ok(stream) => tokio::select! {
                    entered = relay::enter(stream, &self.url, joined, &id, left) => entered,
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
        if let Some((client, asked)) = asker {
            let params = serde_json::json!({ "id": asked });
            let ended =
                serde_json::json!({"jsonrpc": "2.0", "method": PAIR_CODE_ENDED, "params": params});
            let _gone = self.input.send(Input::Answer(client, ended.to_string()));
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
        frame: &serde_json::Value,
    ) {
        match frame.get("method").and_then(serde_json::Value::as_str) {
            Some("_yi/pair_code") => self.pair_code(client, id, frame),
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
    fn pair_code(
        &mut self,
        client: super::ClientId,
        id: Option<serde_json::Value>,
        frame: &serde_json::Value,
    ) {
        let Some(id) = id else { return };
        let params = match frame.get("params") {
            None | Some(serde_json::Value::Null) => Ok(PairCodeParams::default()),
            Some(params) => serde_json::from_value(params.clone()),
        };
        let Ok(PairCodeParams { square }) = params else {
            let why = "_yi/pair_code takes {\"square\": true|false} or nothing";
            return self.send_client(client, super::error_frame(id, -32602, why));
        };
        let Some(peers) = self.peers.clone() else {
            let why =
                "this daemon dials no relay; start it with `yi serve --relay`, as yi-host does";
            return self.send_client(client, super::error_frame(id, -32002, why));
        };
        let input = self.input.clone();
        tokio::spawn(async move {
            let minted = peers.open_pairing(square, Some((client, id.clone()))).await;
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

    /// The times a fake relay read a join line from the dialing daemon, which it answers with
    /// `reply`, or with nothing; the connection stays open either way.
    async fn joins(
        name: &str,
        reply: &'static str,
        count: usize,
    ) -> Result<Vec<Instant>, Box<dyn std::error::Error>> {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let mut peers = relayed(name).await?;
        peers.url = listener.local_addr()?.to_string();
        let (told, mut heard) = mpsc::unbounded_channel();
        let relay = tokio::spawn(async move {
            let mut held = Vec::new();
            while let Ok((stream, _)) = listener.accept().await {
                let mut stream = BufReader::new(stream);
                let mut line = String::new();
                if stream.read_line(&mut line).await.is_ok_and(|read| read > 0) {
                    let _gone = stream.write_all(reply.as_bytes()).await;
                    let _gone = told.send(Instant::now());
                }
                held.push(stream);
            }
        });
        let dialing = peers.dial();
        // The first dial asks the machine its name, which takes real time; the waits after do not.
        let mut times = vec![heard.recv().await.ok_or("the relay ended")?];
        tokio::time::pause();
        while times.len() < count {
            let next = tokio::time::timeout(Duration::from_secs(3600), heard.recv()).await;
            times.push(next?.ok_or("the relay ended")?);
        }
        dialing.abort();
        relay.abort();
        Ok(times)
    }

    /// Dies when a relay that took the join and then went silent, as after a lost network, is
    /// waited on for ever: no paired phone reaches the daemon again.
    #[tokio::test]
    async fn a_relay_gone_silent_is_dialed_again_past_its_own_limit() -> TestResult {
        let times = joins("silent", "", 2).await?;
        let waited = times[1] - times[0];
        assert!(waited > relay::LIMITS.idle, "{waited:?}");
        Ok(())
    }

    /// Dies when a relay that connects and refuses is dialed every second for ever.
    #[tokio::test]
    async fn a_relay_that_refuses_each_join_is_dialed_less_and_less() -> TestResult {
        let times = joins("refusing", "refused no room\n", 9).await?;
        let last = times[8] - times[7];
        assert!(last >= RETRY_MAX, "still dialed after {last:?}");
        Ok(())
    }

    async fn typed(peers: &Peers) -> Result<PairingCode, Box<dyn std::error::Error>> {
        let answer = peers.clone().open_pairing(false, None).await?;
        Ok(serde_json::from_value::<PairCodeResult>(answer)?.code)
    }

    async fn knock(peers: &Peers, code: &PairingCode) -> Result<TcpStream, String> {
        let id = pair::pairing_rendezvous(code)?;
        let peer = (Role::Peer, Purpose::Pair);
        relay::join(&peers.url, peer, &id, Duration::from_secs(2)).await
    }

    /// Dies when a code's wait at the relay outlives the code: a re-wait asked for the whole ten
    /// minutes, so the last one stood up to ten minutes past the code's end.
    #[tokio::test]
    async fn a_codes_wait_ends_with_the_codes_life() -> TestResult {
        let peers = relayed("life").await?;
        let code = PairingCode::parse("7K4M-2P9Q")?;
        let minted = std::time::Instant::now()
            .checked_sub(pair::CODE_LIFE - Duration::from_millis(300))
            .ok_or("clock too young")?;
        peers.pairing.open(code.clone(), minted);
        let first = relay::connect(&peers.url).await?;
        let id = pair::pairing_rendezvous(&code)?;
        let waiting = tokio::spawn(peers.clone().wait_under(first, code.clone(), id, None));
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
        let old = typed(&peers).await?;
        tokio::time::sleep(Duration::from_millis(500)).await;
        let new = typed(&peers).await?;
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
        let code = typed(&peers).await?;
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
        let code = typed(&peers).await?;
        tokio::time::sleep(Duration::from_millis(300)).await;
        let id = pair::pairing_rendezvous(&code)?;
        let host = (Role::Host, Purpose::Pair);
        let squat = relay::join(&peers.url, host, &id, Duration::from_secs(10)).await;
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

    /// Dies when a square is offered while the typed code's wait still stands: a watcher of the
    /// screen would then try the typed code's 25 secret bits instead of the square's 128.
    #[tokio::test]
    async fn a_square_ends_the_typed_codes_wait_and_pairs_under_its_own_link() -> TestResult {
        let peers = relayed("square").await?;
        let old = typed(&peers).await?;
        tokio::time::sleep(Duration::from_millis(500)).await;
        let answer = peers.clone().open_pairing(true, None).await?;
        let square: PairSquareResult = serde_json::from_value(answer)?;
        tokio::time::sleep(Duration::from_millis(500)).await;
        let gone = knock(&peers, &old)
            .await
            .err()
            .ok_or("the typed code still waited beside the square")?;
        assert!(gone.ends_with("no host is waiting under this id"), "{gone}");
        assert_eq!(square.link.relay, peers.url);
        assert_eq!(square.rows, pair::square::rows(&square.link.to_string())?);
        let laptop = std::env::temp_dir().join(format!("yi-peer-scan-{}", std::process::id()));
        let stream = knock(&peers, &square.link.code).await?;
        let paired = pair::pair(stream, &laptop, &square.link.code, &pair::hello().await).await;
        assert!(paired.is_ok(), "{:?}", paired.err());
        Ok(())
    }

    /// Dies when a square is minted round a link a phone's parser refuses, here a relay name
    /// with a trailing dot: the typed code stays open and the refusal names why.
    #[tokio::test]
    async fn a_square_whose_link_a_phone_refuses_is_refused_by_name() -> TestResult {
        let mut peers = relayed("refused").await?;
        let typed = peers.pairing.mint()?;
        peers.url = "localhost.:1".to_owned();
        let refused = peers.clone().open_pairing(true, None).await.err();
        let refused = refused.ok_or("a square was drawn round a link a phone refuses")?;
        assert!(refused.contains("a link a phone refuses"), "{refused}");
        assert!(
            peers.pairing.left(&typed).is_some(),
            "the typed code was replaced"
        );
        Ok(())
    }

    /// Dies when the client that asked for a square is not told once the host stops waiting
    /// under it, which leaves a spent square on its screen.
    #[tokio::test]
    async fn the_asker_hears_when_its_code_ends() -> TestResult {
        let mut peers = relayed("ended").await?;
        let (told, mut heard) = mpsc::unbounded_channel();
        peers.input = told;
        let asked = Some((7, serde_json::json!(41)));
        peers.clone().open_pairing(true, asked).await?;
        tokio::time::sleep(Duration::from_millis(300)).await;
        typed(&peers).await?;
        let line = tokio::time::timeout(Duration::from_secs(5), heard.recv()).await?;
        let Some(Input::Answer(7, line)) = line else {
            return Err("the asker was not told".into());
        };
        let said: serde_json::Value = serde_json::from_str(&line)?;
        assert_eq!(said["method"], PAIR_CODE_ENDED, "{line}");
        assert_eq!(
            said["params"]["id"], 41,
            "the notice names no request: {line}"
        );
        Ok(())
    }

    /// Dies when a square too long for a version-10 code is found only after the typed code's
    /// wait was ended and the relay dialed, instead of refused by its length up front.
    #[tokio::test]
    async fn a_link_too_long_for_a_square_is_refused_before_anything_is_minted() -> TestResult {
        let mut peers = relayed("long").await?;
        let typed = peers.pairing.mint()?;
        let label = "a".repeat(63);
        peers.url = format!("{label}.{label}.{label}.{}:1", "a".repeat(50));
        let refused = peers.clone().open_pairing(true, None).await.err();
        let refused = refused.ok_or("a square was drawn round a link too long for one")?;
        assert!(
            refused.contains("past the 271 a square code holds"),
            "{refused}"
        );
        assert!(
            peers.pairing.left(&typed).is_some(),
            "the typed code was replaced"
        );
        Ok(())
    }
}
