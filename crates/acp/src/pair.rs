//! The laptop-to-host channel: pairing is SPAKE2 over the typed code keying Noise `XXpsk3`, every
//! later connection Noise `KK` between pinned keys, over the stream the relay joined.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use snow::{Builder, HandshakeState, TransportState};
use spake2::{Ed25519Group, Identity, Password, Spake2};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, DuplexStream};
use yi_types::pairing::{KeyFile, NoiseKey, PairHello, PairedClient, PairedClients, PairingCode};
pub use yi_types::pairing_wire::host_rendezvous;
use yi_types::pairing_wire::{
    CONNECT_PROLOGUE, FRAME_MAX as FRAME, HKDF_INFO_PSK, HKDF_INFO_RENDEZVOUS, HKDF_SALT,
    NOISE_CONNECT as KK, NOISE_PAIR as PAIR, OPEN_CONNECT, OPEN_PAIR, PAIR_PROLOGUE, PSK_POSITION,
    RELAY_FRAME_MARK, SPAKE2_ID_HOST, SPAKE2_ID_JOINER, TAG_LEN as TAG, VERDICT_GO as GO,
    VERDICT_REFUSED as REFUSED,
};
pub const CODE_LIFE: Duration = Duration::from_secs(600);
const HANDSHAKE: Duration = Duration::from_secs(30);
pub(crate) const RELAY_CUT: &str = "the relay cut the connection: ";

#[derive(Clone, Copy)]
pub enum Side {
    Daemon,
    Client,
}

fn key_path(home: &Path, side: Side) -> PathBuf {
    let name = match side {
        Side::Daemon => "daemon.json",
        Side::Client => "client.json",
    };
    home.join(".yi/keys").join(name)
}

fn paired_path(home: &Path) -> PathBuf {
    home.join(".yi/paired.json")
}

/// This side's long-lived key pair, made on first use and kept owner-only.
pub fn keys(home: &Path, side: Side) -> Result<KeyFile, String> {
    let path = key_path(home, side);
    if let Ok(text) = std::fs::read_to_string(&path) {
        return serde_json::from_str(&text).map_err(|error| format!("{}: {error}", path.display()));
    }
    let made = noise(KK)?
        .generate_keypair()
        .map_err(|error| error.to_string())?;
    let key = |bytes: &[u8]| <[u8; 32]>::try_from(bytes).map(NoiseKey);
    let (Ok(public), Ok(private)) = (key(&made.public), key(&made.private)) else {
        return Err("the Noise library made a key that is not 32 bytes".to_owned());
    };
    let file = KeyFile {
        version: 1,
        public,
        private,
        extra: Default::default(),
    };
    let text = serde_json::to_string_pretty(&file).map_err(|error| error.to_string())?;
    write_private(&path, &text).map_err(|error| format!("{}: {error}", path.display()))?;
    Ok(file)
}

fn write_private(path: &Path, text: &str) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let dir = path.parent().ok_or(std::io::ErrorKind::NotFound)?;
    std::fs::create_dir_all(dir)?;
    let staging = dir.join(format!(".pair.{}", std::process::id()));
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&staging)?;
    file.write_all(text.as_bytes())?;
    file.sync_all()?;
    std::fs::rename(&staging, path)
}

pub fn paired(home: &Path) -> PairedClients {
    let text = std::fs::read_to_string(paired_path(home)).unwrap_or_default();
    serde_json::from_str(&text).unwrap_or(PairedClients {
        version: 1,
        ..Default::default()
    })
}

fn save_paired(home: &Path, list: &PairedClients) -> Result<(), String> {
    let text = serde_json::to_string_pretty(list).map_err(|error| error.to_string())?;
    let path = paired_path(home);
    write_private(&path, &text).map_err(|error| format!("{}: {error}", path.display()))
}

/// `yi daemon unpair <name>`: false when no client of that name was paired.
pub fn unpair(home: &Path, name: &str) -> Result<bool, String> {
    let mut list = paired(home);
    let gone = list.clients.remove(name).is_some();
    if gone {
        save_paired(home, &list)?;
    }
    Ok(gone)
}

fn noise<'a>(pattern: &str) -> Result<Builder<'a>, String> {
    let params = pattern
        .parse()
        .map_err(|error| format!("{pattern}: {error:?}"))?;
    Ok(Builder::new(params))
}

// Invariant: production draws its own ephemeral keys; only a test sets this (initiator,
// responder) pair, so a recorded exchange replays byte for byte.
#[cfg(test)]
thread_local! {
    static EPHEMERAL: std::cell::Cell<[Option<[u8; 32]>; 2]> = const { std::cell::Cell::new([None; 2]) };
}

fn start(builder: Builder<'_>, initiator: bool) -> Result<HandshakeState, String> {
    #[cfg(test)]
    let fixed = EPHEMERAL.with(|pair| pair.get()[usize::from(!initiator)]);
    #[cfg(test)]
    let builder = match fixed.as_ref() {
        Some(key) => builder.fixed_ephemeral_key_for_testing_only(key),
        None => builder,
    };
    let built = if initiator {
        builder.build_initiator()
    } else {
        builder.build_responder()
    };
    built.map_err(|error| error.to_string())
}

fn expand(secret: &[u8], info: &'static [u8]) -> Result<[u8; 32], String> {
    let salt = ring::hkdf::Salt::new(ring::hkdf::HKDF_SHA256, HKDF_SALT);
    let mut out = [0u8; 32];
    let info = [info];
    salt.extract(secret)
        .expand(&info, ring::hkdf::HKDF_SHA256)
        .and_then(|okm| okm.fill(&mut out))
        .map_err(|_| "HKDF refused a 32-byte key".to_owned())?;
    Ok(out)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// The relay id a pairing waits under: the code's public tag alone, so the relay learns no secret.
pub fn pairing_rendezvous(code: &PairingCode) -> Result<String, String> {
    expand(code.tag().as_bytes(), HKDF_INFO_RENDEZVOUS).map(|id| hex(&id))
}

pub fn mint() -> Result<PairingCode, String> {
    let mut bytes = [0u8; 5];
    ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut bytes)
        .map_err(|_| "the system random source failed".to_owned())?;
    Ok(PairingCode::from_random(bytes))
}

/// A code takes this many attempts, right or wrong: anyone can reach it by its 15-bit public
/// tag, so the cap keeps a stranger to three guesses at its 25 secret bits.
pub const CODE_ATTEMPTS: u32 = 3;

struct Open {
    code: PairingCode,
    minted: Instant,
    tries: u32,
}

/// The host's one live code: it ends when it pairs, after [`CODE_ATTEMPTS`], or after
/// [`CODE_LIFE`], whichever is first.
#[derive(Default)]
pub struct Pairing(Mutex<Option<Open>>);

impl Pairing {
    pub fn mint(&self) -> Result<PairingCode, String> {
        let code = mint()?;
        self.open(code.clone(), Instant::now());
        Ok(code)
    }

    fn open(&self, code: PairingCode, minted: Instant) {
        let open = Open {
            code,
            minted,
            tries: 0,
        };
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = Some(open);
    }

    fn take(&self) -> Result<PairingCode, String> {
        let mut live = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(open) = live.as_mut() else {
            return Err("no pairing code is open, or it was used; run `yi daemon pair` on the host for a new one".to_owned());
        };
        if open.minted.elapsed() >= CODE_LIFE {
            *live = None;
            return Err(
                "the pairing code expired; run `yi daemon pair` on the host for a new one"
                    .to_owned(),
            );
        }
        open.tries = open.tries.saturating_add(1);
        let code = open.code.clone();
        if open.tries >= CODE_ATTEMPTS {
            *live = None;
        }
        Ok(code)
    }

    fn spend(&self, code: &PairingCode) {
        let mut live = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if live.as_ref().is_some_and(|open| open.code == *code) {
            *live = None;
        }
    }

    /// Whether `code` can still be tried, so the daemon waits for another attempt under its tag.
    pub fn is_open(&self, code: &PairingCode) -> bool {
        let live = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        live.as_ref()
            .is_some_and(|open| open.code == *code && open.minted.elapsed() < CODE_LIFE)
    }
}

// Invariant: production draws SPAKE2's scalar from the system; only a test sets these 64 bytes
// for the (joiner, host) sides, so a recorded exchange replays byte for byte.
#[cfg(test)]
thread_local! {
    static SPAKE_RANDOM: std::cell::Cell<[Option<[u8; 64]>; 2]> = const { std::cell::Cell::new([None; 2]) };
}

#[cfg(test)]
struct Fixed([u8; 64]);

#[cfg(test)]
impl rand_core::RngCore for Fixed {
    fn next_u32(&mut self) -> u32 {
        rand_core::impls::next_u32_via_fill(self)
    }
    fn next_u64(&mut self) -> u64 {
        rand_core::impls::next_u64_via_fill(self)
    }
    fn fill_bytes(&mut self, dest: &mut [u8]) {
        for (slot, byte) in dest.iter_mut().zip(self.0) {
            *slot = byte;
        }
    }
    fn try_fill_bytes(&mut self, dest: &mut [u8]) -> Result<(), rand_core::Error> {
        self.fill_bytes(dest);
        Ok(())
    }
}

#[cfg(test)]
impl rand_core::CryptoRng for Fixed {}

fn spake(code: &PairingCode, host: bool) -> (Spake2<Ed25519Group>, Vec<u8>) {
    let password = Password::new(code.as_str());
    let (joiner, hosted) = (
        Identity::new(SPAKE2_ID_JOINER),
        Identity::new(SPAKE2_ID_HOST),
    );
    #[cfg(test)]
    if let Some(bytes) = SPAKE_RANDOM.with(|pair| pair.get()[usize::from(host)]) {
        return if host {
            Spake2::start_b_with_rng(&password, &joiner, &hosted, Fixed(bytes))
        } else {
            Spake2::start_a_with_rng(&password, &joiner, &hosted, Fixed(bytes))
        };
    }
    if host {
        Spake2::start_b(&password, &joiner, &hosted)
    } else {
        Spake2::start_a(&password, &joiner, &hosted)
    }
}

/// The joiner's SPAKE2 frame, then the host's; a wrong code agrees on a different key, which the
/// pre-shared key carries into the handshake, where it fails.
async fn agree<S: AsyncRead + AsyncWrite + Unpin>(
    stream: &mut S,
    code: &PairingCode,
    host: bool,
) -> Result<[u8; 32], String> {
    let (state, mine) = spake(code, host);
    let theirs = if host {
        let theirs = recv(stream).await?;
        send(stream, &mine).await?;
        theirs
    } else {
        send(stream, &mine).await?;
        recv(stream).await?
    };
    let key = state
        .finish(&theirs)
        .map_err(|error| format!("the pairing exchange failed: {error}"))?;
    expand(&key, HKDF_INFO_PSK)
}

async fn send<W: AsyncWrite + Unpin>(write: &mut W, bytes: &[u8]) -> Result<(), String> {
    let len = u16::try_from(bytes.len())
        .map_err(|_| format!("a frame of {} bytes is past {FRAME}", bytes.len()))?;
    let framed = [len.to_be_bytes().as_slice(), bytes].concat();
    write
        .write_all(&framed)
        .await
        .map_err(|error| error.to_string())?;
    write.flush().await.map_err(|error| error.to_string())
}

pub(crate) async fn recv<R: AsyncRead + Unpin>(read: &mut R) -> Result<Vec<u8>, String> {
    let mut len = [0u8; 2];
    read.read_exact(&mut len)
        .await
        .map_err(|_| "the other side closed the connection".to_owned())?;
    let empty = len == RELAY_FRAME_MARK;
    if empty {
        read.read_exact(&mut len)
            .await
            .map_err(|_| "the relay closed the connection".to_owned())?;
    }
    let mut frame = vec![0u8; usize::from(u16::from_be_bytes(len))];
    read.read_exact(&mut frame)
        .await
        .map_err(|_| "the other side closed the connection mid-frame".to_owned())?;
    if empty {
        return Err(format!("{RELAY_CUT}{}", String::from_utf8_lossy(&frame)));
    }
    Ok(frame)
}

async fn handshake<S: AsyncRead + AsyncWrite + Unpin>(
    state: &mut HandshakeState,
    stream: &mut S,
) -> Result<(), String> {
    let mut buf = vec![0u8; FRAME];
    while !state.is_handshake_finished() {
        if state.is_my_turn() {
            let len = state
                .write_message(&[], &mut buf)
                .map_err(|error| error.to_string())?;
            send(stream, buf.get(..len).unwrap_or_default()).await?;
        } else {
            let frame = recv(stream).await?;
            state.read_message(&frame, &mut buf).map_err(|_| {
                "the handshake failed: the other side does not hold the same code or key".to_owned()
            })?;
        }
    }
    Ok(())
}

async fn say<S: AsyncRead + AsyncWrite + Unpin>(
    transport: &mut TransportState,
    stream: &mut S,
    hello: &PairHello,
) -> Result<(), String> {
    let text = serde_json::to_vec(hello).map_err(|error| error.to_string())?;
    let mut buf = vec![0u8; FRAME];
    let len = transport
        .write_message(&text, &mut buf)
        .map_err(|error| error.to_string())?;
    send(stream, buf.get(..len).unwrap_or_default()).await
}

async fn hear<S: AsyncRead + AsyncWrite + Unpin>(
    transport: &mut TransportState,
    stream: &mut S,
) -> Result<PairHello, String> {
    let frame = recv(stream).await?;
    let mut buf = vec![0u8; FRAME];
    let len = transport
        .read_message(&frame, &mut buf)
        .map_err(|_| "the pairing failed: the other side does not hold the same code".to_owned())?;
    serde_json::from_slice(buf.get(..len).unwrap_or_default()).map_err(|error| error.to_string())
}

fn remote(state: &HandshakeState) -> Result<NoiseKey, String> {
    let key = state
        .get_remote_static()
        .ok_or("the handshake named no key")?;
    <[u8; 32]>::try_from(key)
        .map(NoiseKey)
        .map_err(|_| "the other side's key is not 32 bytes".to_owned())
}

/// What a host does with a connection the relay joined: a pairing pins the client and ends;
/// a connection from a pinned key becomes a plaintext stream for the daemon.
pub enum Served {
    Paired(String),
    Admitted(String, DuplexStream),
}

/// Invariant: a key not on the list is refused before the handshake, so no ACP byte is read.
pub async fn host<S>(
    mut stream: S,
    home: &Path,
    pairing: &Pairing,
    me: &PairHello,
) -> Result<Served, String>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let opener = tokio::time::timeout(HANDSHAKE, recv(&mut stream))
        .await
        .map_err(|_| format!("no opening frame in {} s", HANDSHAKE.as_secs()))??;
    let keys = keys(home, Side::Daemon)?;
    match opener.split_first() {
        Some((&OPEN_PAIR, [])) => {
            let code = match pairing.take() {
                Ok(code) => code,
                Err(why) => return refuse(&mut stream, why).await,
            };
            send(&mut stream, &[GO]).await?;
            let (client, them) =
                tokio::time::timeout(HANDSHAKE, by_code(&mut stream, &keys, &code, me, true))
                    .await
                    .map_err(|_| "the pairing handshake took too long".to_owned())??;
            pairing.spend(&code);
            let mut list = paired(home);
            let at = crate::daemon::now_ms();
            let entry = PairedClient {
                key: client,
                paired_ms: at,
                extra: Default::default(),
            };
            list.clients.insert(them.name.clone(), entry);
            save_paired(home, &list)?;
            Ok(Served::Paired(them.name))
        }
        Some((&OPEN_CONNECT, key)) => {
            let Ok(key) = <[u8; 32]>::try_from(key).map(NoiseKey) else {
                return refuse(&mut stream, "a malformed key".to_owned()).await;
            };
            let list = paired(home);
            let Some((name, _)) = list.clients.iter().find(|(_, client)| client.key == key) else {
                let why = format!(
                    "this device is not paired with {}; run `yi host pair` with a fresh code from the host",
                    me.name
                );
                return refuse(&mut stream, why).await;
            };
            let name = name.clone();
            send(&mut stream, &[GO]).await?;
            let mut state = start(
                noise(KK)?
                    .local_private_key(&keys.private.0)
                    .remote_public_key(&key.0)
                    .prologue(&[CONNECT_PROLOGUE, &key.0].concat()),
                false,
            )?;
            tokio::time::timeout(HANDSHAKE, handshake(&mut state, &mut stream))
                .await
                .map_err(|_| "the connection handshake took too long".to_owned())??;
            let transport = state
                .into_transport_mode()
                .map_err(|error| error.to_string())?;
            Ok(Served::Admitted(name, tunnel(transport, stream)))
        }
        _ => refuse(&mut stream, "an unknown opening frame".to_owned()).await,
    }
}

async fn refuse<S: AsyncWrite + Unpin>(stream: &mut S, why: String) -> Result<Served, String> {
    let _told = send(stream, &[[REFUSED].as_slice(), why.as_bytes()].concat()).await;
    Err(why)
}

async fn verdict<S: AsyncRead + Unpin>(stream: &mut S) -> Result<(), String> {
    let frame = recv(stream).await?;
    match frame.split_first() {
        Some((&GO, [])) => Ok(()),
        Some((&REFUSED, why)) => Err(format!(
            "the host refused: {}",
            String::from_utf8_lossy(why)
        )),
        _ => Err("the host answered with an unknown frame".to_owned()),
    }
}

/// The laptop's half of pairing: returns what the host said about itself and its key.
pub async fn pair<S>(
    mut stream: S,
    home: &Path,
    code: &PairingCode,
    me: &PairHello,
) -> Result<(PairHello, NoiseKey), String>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let keys = keys(home, Side::Client)?;
    send(&mut stream, &[OPEN_PAIR]).await?;
    let joined = async {
        verdict(&mut stream).await?;
        by_code(&mut stream, &keys, code, me, false).await
    };
    let (host, them) = tokio::time::timeout(HANDSHAKE, joined)
        .await
        .map_err(|_| "the pairing handshake took too long".to_owned())??;
    Ok((them, host))
}

/// Pairing after the host's go: SPAKE2, the handshake keyed by its result, then the hellos with
/// the host's first; the joiner pins the host's key only once it has read that hello.
async fn by_code<S: AsyncRead + AsyncWrite + Unpin>(
    stream: &mut S,
    keys: &KeyFile,
    code: &PairingCode,
    me: &PairHello,
    host: bool,
) -> Result<(NoiseKey, PairHello), String> {
    let psk = agree(stream, code, host).await?;
    let mut state = start(
        noise(PAIR)?
            .local_private_key(&keys.private.0)
            .psk(PSK_POSITION, &psk)
            .prologue(PAIR_PROLOGUE),
        !host,
    )?;
    handshake(&mut state, stream).await?;
    let other = remote(&state)?;
    let mut transport = state
        .into_transport_mode()
        .map_err(|error| error.to_string())?;
    let them = if host {
        say(&mut transport, stream, me).await?;
        hear(&mut transport, stream).await?
    } else {
        let them = hear(&mut transport, stream).await?;
        say(&mut transport, stream, me).await?;
        them
    };
    Ok((other, them))
}

/// The laptop's half of every later connection: a plaintext stream to the host's daemon.
pub async fn connect<S>(mut stream: S, home: &Path, host: &NoiseKey) -> Result<DuplexStream, String>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let keys = keys(home, Side::Client)?;
    send(
        &mut stream,
        &[[OPEN_CONNECT].as_slice(), &keys.public.0].concat(),
    )
    .await?;
    verdict(&mut stream).await?;
    let mut state = start(
        noise(KK)?
            .local_private_key(&keys.private.0)
            .remote_public_key(&host.0)
            .prologue(&[CONNECT_PROLOGUE, &keys.public.0].concat()),
        true,
    )?;
    tokio::time::timeout(HANDSHAKE, handshake(&mut state, &mut stream))
        .await
        .map_err(|_| "the connection handshake took too long".to_owned())??;
    let transport = state
        .into_transport_mode()
        .map_err(|error| error.to_string())?;
    Ok(tunnel(transport, stream))
}

/// Plaintext in, ciphertext frames out, and back: the returned end is an ordinary byte stream.
fn tunnel<S>(transport: TransportState, stream: S) -> DuplexStream
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let (ours, theirs) = tokio::io::duplex(FRAME);
    let (mut plain_read, mut plain_write) = tokio::io::split(ours);
    let (mut net_read, mut net_write) = tokio::io::split(stream);
    let transport = Arc::new(Mutex::new(transport));
    let sealer = Arc::clone(&transport);
    tokio::spawn(async move {
        let (mut chunk, mut sealed) = (vec![0u8; FRAME - TAG], vec![0u8; FRAME]);
        while let Ok(read) = plain_read.read(&mut chunk).await {
            let Some(plain) = chunk.get(..read).filter(|plain| !plain.is_empty()) else {
                break;
            };
            let len = sealer
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .write_message(plain, &mut sealed);
            let Ok(len) = len else { break };
            if send(&mut net_write, sealed.get(..len).unwrap_or_default())
                .await
                .is_err()
            {
                break;
            }
        }
        let _ = net_write.shutdown().await;
    });
    tokio::spawn(async move {
        let mut plain = vec![0u8; FRAME];
        loop {
            let frame = match recv(&mut net_read).await {
                Ok(frame) => frame,
                Err(why) if why.starts_with(RELAY_CUT) => break eprintln!("{why}"),
                Err(_) => break,
            };
            let len = transport
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .read_message(&frame, &mut plain);
            let Ok(len) = len else { break };
            if plain_write
                .write_all(plain.get(..len).unwrap_or_default())
                .await
                .is_err()
            {
                break;
            }
        }
        let _ = plain_write.shutdown().await;
    });
    theirs
}

/// The name, system and architecture this machine pairs under.
pub async fn hello() -> PairHello {
    let named = tokio::process::Command::new("hostname")
        .arg("-s")
        .output()
        .await;
    let name = named
        .ok()
        .and_then(|out| String::from_utf8(out.stdout).ok())
        .map(|name| name.trim().to_owned())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "host".to_owned());
    PairHello {
        name,
        os: std::env::consts::OS.to_owned(),
        arch: std::env::consts::ARCH.to_owned(),
        extra: Default::default(),
    }
}

#[cfg(test)]
mod replay;

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    pub(super) fn home(name: &str) -> Result<PathBuf, std::io::Error> {
        let dir = std::env::temp_dir().join(format!("yi-pair-{name}-{}", std::process::id()));
        let _fresh = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir)?;
        Ok(dir)
    }

    fn named(name: &str) -> PairHello {
        PairHello {
            name: name.to_owned(),
            os: "linux".to_owned(),
            arch: "aarch64".to_owned(),
            extra: Default::default(),
        }
    }

    /// Both halves of one pairing over an in-memory pipe, as the relay would join them.
    async fn run_pairing(
        host_home: &Path,
        laptop_home: &Path,
        pairing: &Pairing,
        typed: &PairingCode,
    ) -> (
        Result<Served, String>,
        Result<(PairHello, NoiseKey), String>,
    ) {
        let (host_end, laptop_end) = tokio::io::duplex(FRAME);
        let (forge, laptop) = (named("forge"), named("laptop"));
        tokio::join!(
            host(host_end, host_home, pairing, &forge),
            pair(laptop_end, laptop_home, typed, &laptop),
        )
    }

    #[tokio::test]
    async fn the_right_code_pins_each_sides_key_on_the_other() -> TestResult {
        let (host_home, laptop_home) = (home("right-host")?, home("right-laptop")?);
        let pairing = Pairing::default();
        let code = pairing.mint()?;
        let (served, paired_with) = run_pairing(&host_home, &laptop_home, &pairing, &code).await;
        assert!(matches!(served, Ok(Served::Paired(ref name)) if name == "laptop"));
        let (host_said, host_key) = paired_with?;
        assert_eq!(host_said.name, "forge");
        assert_eq!(host_key, keys(&host_home, Side::Daemon)?.public);
        let pinned = paired(&host_home)
            .clients
            .get("laptop")
            .map(|client| client.key);
        assert_eq!(pinned, Some(keys(&laptop_home, Side::Client)?.public));
        Ok(())
    }

    #[tokio::test]
    async fn a_wrong_code_pins_nothing_on_either_side() -> TestResult {
        let (host_home, laptop_home) = (home("wrong-host")?, home("wrong-laptop")?);
        let pairing = Pairing::default();
        let _shown = pairing.mint()?;
        let typed = PairingCode::parse("0000-0000")?;
        let (served, paired_with) = run_pairing(&host_home, &laptop_home, &pairing, &typed).await;
        assert!(served.is_err(), "the host accepted a wrong code");
        assert!(
            paired_with.is_err(),
            "the laptop believed a wrong code paired"
        );
        assert!(paired(&host_home).clients.is_empty());
        Ok(())
    }

    #[tokio::test]
    async fn an_expired_code_is_refused_with_its_reason() -> TestResult {
        let (host_home, laptop_home) = (home("expired-host")?, home("expired-laptop")?);
        let pairing = Pairing::default();
        let code = pairing.mint()?;
        let stale = Instant::now()
            .checked_sub(CODE_LIFE + Duration::from_secs(1))
            .ok_or("clock too young")?;
        pairing.open(code.clone(), stale);
        let (served, paired_with) = run_pairing(&host_home, &laptop_home, &pairing, &code).await;
        assert!(matches!(served, Err(ref why) if why.contains("expired")));
        assert!(
            matches!(paired_with, Err(ref why) if why.contains("the pairing code expired")),
            "{paired_with:?}"
        );
        Ok(())
    }

    #[tokio::test]
    async fn a_code_pairs_once_and_its_second_use_is_refused() -> TestResult {
        let (host_home, laptop_home) = (home("twice-host")?, home("twice-laptop")?);
        let pairing = Pairing::default();
        let code = pairing.mint()?;
        let (first, _) = run_pairing(&host_home, &laptop_home, &pairing, &code).await;
        assert!(first.is_ok(), "{:?}", first.err());
        let (second, paired_with) = run_pairing(&host_home, &laptop_home, &pairing, &code).await;
        assert!(second.is_err(), "the same code paired twice");
        assert!(
            matches!(paired_with, Err(ref why) if why.contains("was used")),
            "{paired_with:?}"
        );
        Ok(())
    }

    #[tokio::test]
    async fn an_unpaired_key_is_refused_before_any_acp_byte_and_a_paired_one_carries_bytes()
    -> TestResult {
        let (host_home, laptop_home) = (home("kk-host")?, home("kk-laptop")?);
        let host_key = keys(&host_home, Side::Daemon)?.public;
        let (pairing, forge) = (Pairing::default(), named("forge"));
        let (host_end, laptop_end) = tokio::io::duplex(FRAME);
        let (served, joined) = tokio::join!(
            host(host_end, &host_home, &pairing, &forge),
            connect(laptop_end, &laptop_home, &host_key),
        );
        assert!(
            matches!(served, Err(ref why) if why.contains("not paired")),
            "a stranger's key was admitted"
        );
        assert!(matches!(joined, Err(ref why) if why.contains("not paired with forge")));

        let code = pairing.mint()?;
        let (paired_now, _) = run_pairing(&host_home, &laptop_home, &pairing, &code).await;
        assert!(paired_now.is_ok());
        let (host_end, laptop_end) = tokio::io::duplex(FRAME);
        let (served, joined) = tokio::join!(
            host(host_end, &host_home, &pairing, &forge),
            connect(laptop_end, &laptop_home, &host_key),
        );
        let (Ok(Served::Admitted(name, mut at_host)), Ok(mut at_laptop)) = (served, joined) else {
            return Err("a paired key was refused".into());
        };
        assert_eq!(name, "laptop");
        at_laptop.write_all(b"{\"jsonrpc\":\"2.0\"}\n").await?;
        let mut line = [0u8; 18];
        at_host.read_exact(&mut line).await?;
        assert_eq!(&line, b"{\"jsonrpc\":\"2.0\"}\n");

        assert!(unpair(&host_home, "laptop")?);
        let (host_end, laptop_end) = tokio::io::duplex(FRAME);
        let (served, _) = tokio::join!(
            host(host_end, &host_home, &pairing, &forge),
            connect(laptop_end, &laptop_home, &host_key),
        );
        assert!(served.is_err(), "an unpaired client still connected");
        Ok(())
    }

    /// Dies when the relay id carries any of the five secret characters, which anyone who reads
    /// the relay's plain join line could then test guesses against on their own machines.
    #[test]
    fn the_relay_id_names_only_the_public_tag() -> TestResult {
        let id = |typed: &str| {
            PairingCode::parse(typed)
                .map_err(|error| error.to_string())
                .and_then(|code| pairing_rendezvous(&code))
        };
        assert_eq!(id("7K4M-2P9Q")?, id("7K4Z-ZZZZ")?);
        assert_ne!(id("7K4M-2P9Q")?, id("7K5M-2P9Q")?);
        Ok(())
    }

    async fn wrong_attempts(
        host_home: &Path,
        laptop_home: &Path,
        pairing: &Pairing,
        count: u32,
    ) -> TestResult {
        let wrong = PairingCode::parse("7K4M-2P9R")?;
        for _ in 0..count {
            let (served, paired_with) = run_pairing(host_home, laptop_home, pairing, &wrong).await;
            assert!(
                served.is_err() && paired_with.is_err(),
                "a wrong code paired"
            );
        }
        Ok(())
    }

    /// Dies when a wrong attempt spends the code early: a stranger who found the public tag
    /// would then burn every pairing with one guess.
    #[tokio::test]
    async fn the_last_allowed_attempt_still_pairs_after_wrong_ones() -> TestResult {
        let (host_home, laptop_home) = (home("cap-host")?, home("cap-laptop")?);
        let (pairing, right) = (Pairing::default(), PairingCode::parse("7K4M-2P9Q")?);
        pairing.open(right.clone(), Instant::now());
        wrong_attempts(&host_home, &laptop_home, &pairing, CODE_ATTEMPTS - 1).await?;
        let (served, paired_with) = run_pairing(&host_home, &laptop_home, &pairing, &right).await;
        assert!(
            matches!(served, Ok(Served::Paired(_))),
            "{:?}",
            served.err()
        );
        assert!(paired_with.is_ok(), "{:?}", paired_with.err());
        Ok(())
    }

    /// Dies when wrong codes do not spend the code, which leaves a stranger unlimited guesses at
    /// the 25 secret bits for the code's whole life.
    #[tokio::test]
    async fn wrong_attempts_up_to_the_cap_spend_the_code() -> TestResult {
        let (host_home, laptop_home) = (home("spent-host")?, home("spent-laptop")?);
        let (pairing, right) = (Pairing::default(), PairingCode::parse("7K4M-2P9Q")?);
        pairing.open(right.clone(), Instant::now());
        wrong_attempts(&host_home, &laptop_home, &pairing, CODE_ATTEMPTS).await?;
        let (served, paired_with) = run_pairing(&host_home, &laptop_home, &pairing, &right).await;
        assert!(served.is_err(), "the right code paired after the cap");
        assert!(
            matches!(paired_with, Err(ref why) if why.contains("was used")),
            "{paired_with:?}"
        );
        assert!(paired(&host_home).clients.is_empty());
        Ok(())
    }

    /// The host's half of a pipe: it forwards its first `open` writes and swallows the rest, and
    /// stays open after the host lets go, so only the joiner's own limit can end its wait.
    struct Stall {
        inner: Option<DuplexStream>,
        open: usize,
        keep: Arc<Mutex<Vec<DuplexStream>>>,
    }

    impl Drop for Stall {
        fn drop(&mut self) {
            if let Some(inner) = self.inner.take() {
                self.keep
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .push(inner);
            }
        }
    }

    fn gone() -> std::io::Error {
        std::io::ErrorKind::NotConnected.into()
    }

    impl AsyncRead for Stall {
        fn poll_read(
            mut self: std::pin::Pin<&mut Self>,
            cx: &mut std::task::Context<'_>,
            buf: &mut tokio::io::ReadBuf<'_>,
        ) -> std::task::Poll<std::io::Result<()>> {
            match self.inner.as_mut() {
                Some(inner) => std::pin::Pin::new(inner).poll_read(cx, buf),
                None => std::task::Poll::Ready(Err(gone())),
            }
        }
    }

    impl AsyncWrite for Stall {
        fn poll_write(
            mut self: std::pin::Pin<&mut Self>,
            cx: &mut std::task::Context<'_>,
            data: &[u8],
        ) -> std::task::Poll<std::io::Result<usize>> {
            if self.open == 0 {
                return std::task::Poll::Ready(Ok(data.len()));
            }
            let Some(inner) = self.inner.as_mut() else {
                return std::task::Poll::Ready(Err(gone()));
            };
            let polled = std::pin::Pin::new(inner).poll_write(cx, data);
            if let std::task::Poll::Ready(Ok(_)) = polled {
                self.open = self.open.saturating_sub(1);
            }
            polled
        }

        fn poll_flush(
            mut self: std::pin::Pin<&mut Self>,
            cx: &mut std::task::Context<'_>,
        ) -> std::task::Poll<std::io::Result<()>> {
            match self.inner.as_mut() {
                Some(inner) => std::pin::Pin::new(inner).poll_flush(cx),
                None => std::task::Poll::Ready(Ok(())),
            }
        }

        fn poll_shutdown(
            self: std::pin::Pin<&mut Self>,
            _cx: &mut std::task::Context<'_>,
        ) -> std::task::Poll<std::io::Result<()>> {
            std::task::Poll::Ready(Ok(()))
        }
    }

    /// Dies when the joiner waits without limit for a host that finished the handshake and never
    /// said hello: `yi host pair` hung there before the hello joined the handshake's limit.
    #[tokio::test(start_paused = true)]
    async fn a_host_that_never_says_hello_is_left_at_the_handshake_limit() -> TestResult {
        let (host_home, laptop_home) = (home("stall-host")?, home("stall-laptop")?);
        let pairing = Pairing::default();
        let code = pairing.mint()?;
        let (host_end, laptop_end) = tokio::io::duplex(FRAME);
        let keep = Arc::default();
        let stall = Stall {
            inner: Some(host_end),
            open: 3,
            keep: Arc::clone(&keep),
        };
        let (forge, laptop) = (named("forge"), named("laptop"));
        let both = async {
            tokio::join!(
                host(stall, &host_home, &pairing, &forge),
                pair(laptop_end, &laptop_home, &code, &laptop),
            )
        };
        let (_, paired_with) = tokio::time::timeout(HANDSHAKE * 4, both)
            .await
            .map_err(|_| "the joiner was still waiting at four times the handshake limit")?;
        assert!(
            matches!(paired_with, Err(ref why) if why.contains("took too long")),
            "{paired_with:?}"
        );
        Ok(())
    }

    #[test]
    fn the_key_file_is_owner_only() -> TestResult {
        use std::os::unix::fs::PermissionsExt;
        let dir = home("mode")?;
        let made = keys(&dir, Side::Client)?;
        let path = key_path(&dir, Side::Client);
        assert_eq!(
            std::fs::metadata(&path)?.permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(
            keys(&dir, Side::Client)?,
            made,
            "a second call made a new key"
        );
        Ok(())
    }
}
