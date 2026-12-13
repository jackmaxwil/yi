//! One pairing and one connect between fixed keys, replayed through this channel's own code and
//! checked frame by frame against the fixture the phone's client is tested with too.

use std::pin::Pin;
use std::task::{Context, Poll};

use serde_json::{Value, json};
use tokio::io::ReadBuf;

use spake2::{Ed25519Group, Group};

use super::{
    Arc, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, DuplexStream, EPHEMERAL, FRAME,
    Instant, KeyFile, Mutex, NoiseKey, PairHello, Pairing, PairingCode, Path, PoisonError,
    SPAKE_RANDOM, Served, Side, Slot, connect, hex, host, key_path, pair, pairing_rendezvous,
    write_private,
};

type TestResult = Result<(), Box<dyn std::error::Error>>;
type Log = Arc<Mutex<Vec<(&'static str, Vec<u8>)>>>;

const FIXTURE: &str = include_str!("../../../types/tests/fixtures/pairing-channel-v4.json");
const SQUARE: &str = include_str!("../../../types/tests/fixtures/pairing-channel-v5.json");

/// A stream that remembers every write, tagged with the side that made it.
struct Tee {
    inner: DuplexStream,
    from: &'static str,
    log: Log,
}

impl AsyncRead for Tee {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_read(cx, buf)
    }
}

impl AsyncWrite for Tee {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        data: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        let polled = Pin::new(&mut self.inner).poll_write(cx, data);
        if let Poll::Ready(Ok(len)) = polled {
            let kept = data.get(..len).unwrap_or_default().to_vec();
            self.log
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push((self.from, kept));
        }
        polled
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

fn tee(from: &'static str, inner: DuplexStream, log: &Log) -> Tee {
    Tee {
        inner,
        from,
        log: Arc::clone(log),
    }
}

fn text<'a>(doc: &'a Value, at: &str) -> Result<&'a str, String> {
    doc.pointer(at)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("the fixture has no text at {at}"))
}

fn key(doc: &Value, at: &str) -> Result<NoiseKey, Box<dyn std::error::Error>> {
    Ok(NoiseKey::parse(text(doc, at)?)?)
}

fn hello(doc: &Value, at: &str) -> Result<PairHello, Box<dyn std::error::Error>> {
    Ok(serde_json::from_value(
        doc.pointer(at).cloned().unwrap_or_default(),
    )?)
}

fn install(home: &Path, side: Side, public: NoiseKey, private: NoiseKey) -> TestResult {
    let file = KeyFile {
        version: 1,
        public,
        private,
        extra: Default::default(),
    };
    write_private(&key_path(home, side), &serde_json::to_string(&file)?)?;
    Ok(())
}

/// Each write is one frame: a big-endian length, then that many bytes.
fn frames(log: &Log) -> Result<Value, String> {
    let log = log.lock().unwrap_or_else(PoisonError::into_inner);
    let mut out = Vec::new();
    for (from, wire) in log.iter() {
        let (len, body) = wire
            .split_at_checked(2)
            .ok_or("a write shorter than a length")?;
        let len = len
            .try_into()
            .map(u16::from_be_bytes)
            .map_err(|_| "no length")?;
        if usize::from(len) != body.len() {
            return Err(format!(
                "a write of {} bytes held a {len}-byte frame",
                body.len()
            ));
        }
        out.push(json!({ "from": from, "hex": hex(body) }));
    }
    Ok(Value::Array(out))
}

fn set_ephemerals(doc: &Value, at: &str) -> Result<(), Box<dyn std::error::Error>> {
    let client = key(doc, &format!("{at}/clientEphemeral"))?.0;
    let host = key(doc, &format!("{at}/hostEphemeral"))?.0;
    EPHEMERAL.with(|pair| pair.set([Some(client), Some(host)]));
    Ok(())
}

/// 64 random bytes in hex, read as two 32-byte halves.
fn random64(doc: &Value, at: &str) -> Result<[u8; 64], Box<dyn std::error::Error>> {
    let digits = text(doc, at)?;
    let half = |range| {
        digits
            .get(range)
            .ok_or(format!("{at} is not 128 hex digits"))
    };
    let (low, high) = (
        NoiseKey::parse(half(0..64)?)?,
        NoiseKey::parse(half(64..128)?)?,
    );
    let mut bytes = [0u8; 64];
    for (slot, byte) in bytes.iter_mut().zip(low.0.iter().chain(high.0.iter())) {
        *slot = *byte;
    }
    Ok(bytes)
}

fn set_spake(doc: &Value) -> Result<(), Box<dyn std::error::Error>> {
    let joiner = random64(doc, "/pairing/clientSpakeRandom")?;
    let host = random64(doc, "/pairing/hostSpakeRandom")?;
    SPAKE_RANDOM.with(|pair| pair.set([Some(joiner), Some(host)]));
    Ok(())
}

/// A typed code as a person types it, or a square code's secret as its link carries it.
fn fixture_code(doc: &Value) -> Result<PairingCode, Box<dyn std::error::Error>> {
    Ok(match doc["link"].as_str() {
        Some(link) => yi_types::pairing::PairLink::parse(link)?.code,
        None => PairingCode::parse(text(doc, "/code")?)?,
    })
}

/// Runs the pairing then the connect described by the fixture's inputs, and returns the frames
/// each phase put on the wire.
async fn exchange(doc: &Value) -> Result<(Value, Value), Box<dyn std::error::Error>> {
    let host_home = super::tests::home("replay-host")?;
    let client_home = super::tests::home("replay-client")?;
    install(
        &host_home,
        Side::Daemon,
        key(doc, "/host/public")?,
        key(doc, "/host/private")?,
    )?;
    install(
        &client_home,
        Side::Client,
        key(doc, "/client/public")?,
        key(doc, "/client/private")?,
    )?;
    let code = fixture_code(doc)?;
    let (host_says, client_says) = (hello(doc, "/host/hello")?, hello(doc, "/client/hello")?);

    set_ephemerals(doc, "/pairing")?;
    set_spake(doc)?;
    let pairing = Pairing::default();
    pairing.open(code.clone(), Instant::now());
    let log = Log::default();
    let (host_end, client_end) = tokio::io::duplex(FRAME);
    let (served, paired_with) = tokio::join!(
        host(
            tee("host", host_end, &log),
            &host_home,
            Slot::Pair(&pairing, &code),
            &host_says
        ),
        pair(
            tee("client", client_end, &log),
            &client_home,
            &code,
            &client_says
        ),
    );
    assert!(matches!(served, Ok(Served::Paired(ref name)) if *name == client_says.name));
    assert_eq!(paired_with?.0, host_says);
    let pairing_frames = frames(&log)?;

    set_ephemerals(doc, "/connect")?;
    let log = Log::default();
    let host_public = key(doc, "/host/public")?;
    let (host_end, client_end) = tokio::io::duplex(FRAME);
    let (served, joined) = tokio::join!(
        host(
            tee("host", host_end, &log),
            &host_home,
            Slot::Connect,
            &host_says
        ),
        connect(tee("client", client_end, &log), &client_home, &host_public),
    );
    let (Ok(Served::Admitted(_, mut at_host)), Ok(mut at_client)) = (served, joined) else {
        return Err("the recorded key was refused".into());
    };
    for (from, plain) in [
        ("client", text(doc, "/connect/request")?),
        ("host", text(doc, "/connect/reply")?),
    ] {
        let (near, far) = if from == "client" {
            (&mut at_client, &mut at_host)
        } else {
            (&mut at_host, &mut at_client)
        };
        near.write_all(plain.as_bytes()).await?;
        let mut heard = vec![0u8; plain.len()];
        far.read_exact(&mut heard).await?;
        assert_eq!(heard, plain.as_bytes());
    }
    Ok((pairing_frames, frames(&log)?))
}

/// A typed code's pairing (v4), then a square code's (v5), whose relay id hashes the whole secret.
#[tokio::test]
async fn the_recorded_pairing_and_connect_replay_byte_for_byte() -> TestResult {
    for fixture in [FIXTURE, SQUARE] {
        let doc: Value = serde_json::from_str(fixture)?;
        let (pairing_frames, connect_frames) = exchange(&doc).await?;
        // The fixtures predate the host's last word: one sealed empty frame, its 16-byte tag alone.
        let mut pairing_frames = pairing_frames.as_array().cloned().unwrap_or_default();
        let last = pairing_frames.pop().ok_or("no frames")?;
        assert_eq!(
            (&last["from"], last["hex"].as_str().map(str::len)),
            (&json!("host"), Some(32))
        );
        assert_eq!(Value::Array(pairing_frames), doc["pairing"]["frames"]);
        assert_eq!(connect_frames, doc["connect"]["frames"]);
        assert_eq!(
            pairing_rendezvous(&fixture_code(&doc)?)?,
            text(&doc, "/pairing/rendezvous")?
        );
        assert_eq!(Ed25519Group::name(), text(&doc, "/labels/spake2Group")?);
    }
    Ok(())
}

/// Dies when the host answers a wrong code with a handshake message: with the pre-shared key at
/// message 3, message 2 carried the host's long-lived key under keys a stranger held.
#[tokio::test]
async fn a_wrong_code_gets_its_verdict_and_no_handshake_message() -> TestResult {
    let doc: Value = serde_json::from_str(FIXTURE)?;
    let host_home = super::tests::home("wrong-replay-host")?;
    let client_home = super::tests::home("wrong-replay-client")?;
    install(
        &host_home,
        Side::Daemon,
        key(&doc, "/host/public")?,
        key(&doc, "/host/private")?,
    )?;
    let code = PairingCode::parse(text(&doc, "/code")?)?;
    let wrong = PairingCode::parse("7K4M-2P9R")?;
    set_ephemerals(&doc, "/pairing")?;
    set_spake(&doc)?;
    let pairing = Pairing::default();
    pairing.open(code.clone(), Instant::now());
    let (log, stranger) = (Log::default(), hello(&doc, "/client/hello")?);
    let forge = hello(&doc, "/host/hello")?;
    let (host_end, client_end) = tokio::io::duplex(FRAME);
    let (served, paired_with) = tokio::join!(
        host(
            tee("host", host_end, &log),
            &host_home,
            Slot::Pair(&pairing, &code),
            &forge
        ),
        pair(
            tee("client", client_end, &log),
            &client_home,
            &wrong,
            &stranger
        ),
    );
    assert!(served.is_err() && paired_with.is_err());
    let said: Vec<String> = frames(&log)?
        .as_array()
        .ok_or("no frames")?
        .iter()
        .filter(|frame| frame["from"] == "host")
        .filter_map(|frame| frame["hex"].as_str().map(str::to_owned))
        .collect();
    let verdict = hex(&[b"\x01".as_slice(), b"the code did not match; 2 tries left"].concat());
    assert_eq!(said.len(), 3, "the host sent {said:?}");
    assert_eq!(said.get(2), Some(&verdict), "the host sent {said:?}");
    Ok(())
}
