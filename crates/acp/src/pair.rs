//! The laptop-to-host channel: pairing is SPAKE2 over the typed code keying Noise `XXpsk0`, every
//! later connection Noise `KK` between pinned keys, over the stream the relay joined.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use snow::{Builder, HandshakeState, TransportState};
use spake2::{Ed25519Group, Identity, Password, Spake2};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, DuplexStream};
use yi_types::pairing::{
    KeyFile, NoiseKey, PairHello, PairedClient, PairedClients, PairingCode, PushDevices, hex,
};
pub use yi_types::pairing_wire::host_rendezvous;
use yi_types::pairing_wire::{
    CONNECT_PROLOGUE, FRAME_MAX as FRAME, HKDF_INFO_PSK, HKDF_INFO_RENDEZVOUS, HKDF_SALT,
    NOISE_CONNECT as KK, NOISE_PAIR as PAIR, OPEN_CONNECT, OPEN_PAIR, PAIR_PROLOGUE, PSK_POSITION,
    RELAY_FRAME_MARK, SPAKE2_ID_HOST, SPAKE2_ID_JOINER, TAG_LEN as TAG, VERDICT_GO as GO,
    VERDICT_REFUSED as REFUSED,
};
pub const CODE_LIFE: Duration = Duration::from_secs(600);
const HANDSHAKE: Duration = Duration::from_secs(30);
/// Incident: a peer that sent nothing, or one byte, held the host off the relay for the whole
/// handshake limit; a real joiner sends each frame before message 1 as soon as it can.
pub const OPENER: Duration = Duration::from_secs(5);
/// Incident: a host's refusal carried ESC sequences to the typist's terminal, so its words are
/// shown without control or hidden characters and cut at this many characters.
const SAID: usize = 200;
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

/// Invariant: an unreadable list is an error, not empty; the next save would drop every pin.
pub fn paired(home: &Path) -> Result<PairedClients, String> {
    let path = paired_path(home);
    match std::fs::read_to_string(&path) {
        Ok(text) => {
            serde_json::from_str(&text).map_err(|error| format!("{}: {error}", path.display()))
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(PairedClients {
            version: 1,
            ..Default::default()
        }),
        Err(error) => Err(format!("{}: {error}", path.display())),
    }
}

fn save_paired(home: &Path, list: &PairedClients) -> Result<(), String> {
    let text = serde_json::to_string_pretty(list).map_err(|error| error.to_string())?;
    let path = paired_path(home);
    write_private(&path, &text).map_err(|error| format!("{}: {error}", path.display()))
}

/// `yi daemon unpair <name>`: false when no client of that name was paired.
pub fn unpair(home: &Path, name: &str) -> Result<bool, String> {
    let mut list = paired(home)?;
    let gone = list.clients.remove(name).is_some();
    if gone {
        save_paired(home, &list)?;
    }
    Ok(gone)
}

fn push_path(home: &Path) -> PathBuf {
    home.join(".yi/push.json")
}

pub fn pushes(home: &Path) -> PushDevices {
    let text = std::fs::read_to_string(push_path(home)).unwrap_or_default();
    serde_json::from_str(&text).unwrap_or(PushDevices {
        version: 1,
        ..Default::default()
    })
}

/// Owner-only, since a token in it lets its holder push to the device.
pub fn save_pushes(home: &Path, list: &PushDevices) -> Result<(), String> {
    let text = serde_json::to_string_pretty(list).map_err(|error| error.to_string())?;
    let path = push_path(home);
    write_private(&path, &text).map_err(|error| format!("{}: {error}", path.display()))
}

fn noise<'a>(pattern: &str) -> Result<Builder<'a>, String> {
    let params = pattern
        .parse()
        .map_err(|error| format!("{pattern}: {error:?}"))?;
    Ok(Builder::new(params))
}

/// What a test fixes for one side: its ephemeral key and the bytes SPAKE2 draws its scalar from.
#[cfg(test)]
#[derive(Clone, Copy, Default)]
struct Draws {
    ephemeral: Option<[u8; 32]>,
    spake: Option<[u8; 64]>,
}

// Invariant: production draws its own randomness; only a test fixes this (joiner, host) pair,
// so a recorded exchange replays byte for byte.
#[cfg(test)]
thread_local! {
    static FIXED: std::cell::Cell<[Draws; 2]> = const {
        std::cell::Cell::new([Draws { ephemeral: None, spake: None }; 2])
    };
}

fn start(builder: Builder<'_>, initiator: bool) -> Result<HandshakeState, String> {
    #[cfg(test)]
    let fixed = FIXED.with(|pair| pair.get()[usize::from(!initiator)].ephemeral);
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

/// The relay id a pairing waits under: a typed code's public tag alone, so the relay learns no
/// secret, or a hash of a square code's whole secret, 128 bits no one guesses back from it.
pub fn pairing_rendezvous(code: &PairingCode) -> Result<String, String> {
    expand(code.tag().as_bytes(), HKDF_INFO_RENDEZVOUS).map(|id| hex(&id))
}

fn random<const N: usize>() -> Result<[u8; N], String> {
    let mut bytes = [0u8; N];
    ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut bytes)
        .map_err(|_| "the system random source failed".to_owned())?;
    Ok(bytes)
}

/// A code takes this many guesses, each a SPAKE2 message that reached the host: anyone can reach
/// it by its 15-bit public tag, so the cap keeps a stranger to three guesses at its 25 secret bits.
pub const CODE_ATTEMPTS: u32 = 3;
pub(crate) const SPENT: &str =
    "this code was spent by wrong attempts; run `yi daemon pair` on the host for a new one";
const MISMATCH: &str = "the code did not match";

struct Open {
    code: PairingCode,
    minted: Instant,
    tries: u32,
    spent: bool,
}

/// The host's one live code: it ends when a handshake under it starts, after [`CODE_ATTEMPTS`]
/// wrong guesses, or after [`CODE_LIFE`], whichever is first.
#[derive(Default)]
pub struct Pairing(Mutex<Option<Open>>);

impl Pairing {
    pub fn mint(&self) -> Result<PairingCode, String> {
        let code = PairingCode::from_random(random()?);
        self.open(code.clone(), Instant::now());
        Ok(code)
    }

    /// A square code's secret, in place of any code still open: the host never waits under a
    /// typed code's public tag beside it, so a watcher of the square has nothing weaker to try.
    pub fn mint_square(&self) -> Result<PairingCode, String> {
        let code = PairingCode::square(random()?);
        self.open(code.clone(), Instant::now());
        Ok(code)
    }

    pub(crate) fn open(&self, code: PairingCode, minted: Instant) {
        let open = Open {
            code,
            minted,
            tries: 0,
            spent: false,
        };
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = Some(open);
    }

    /// The code `tag_of` waits under, if it can still be guessed; `guess` counts one guess.
    fn check(&self, tag_of: &PairingCode, guess: bool) -> Result<u32, String> {
        let mut live = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(open) = live.as_mut().filter(|open| open.code == *tag_of) else {
            return Err("no pairing code is open, or it was used; run `yi daemon pair` on the host for a new one".to_owned());
        };
        if open.minted.elapsed() >= CODE_LIFE {
            *live = None;
            return Err(
                "the pairing code expired; run `yi daemon pair` on the host for a new one"
                    .to_owned(),
            );
        }
        if open.spent || open.tries >= CODE_ATTEMPTS {
            return Err(SPENT.to_owned());
        }
        if guess {
            open.tries = open.tries.saturating_add(1);
        }
        Ok(CODE_ATTEMPTS.saturating_sub(open.tries))
    }

    /// A wrong guess: what the joiner is told, and the code is spent once no guess is left.
    fn missed(&self, code: &PairingCode, left: u32) -> String {
        if left > 0 {
            let tries = if left == 1 { "try" } else { "tries" };
            return format!("{MISMATCH}; {left} {tries} left");
        }
        let mut live = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(open) = live.as_mut().filter(|open| open.code == *code) {
            open.spent = true;
        }
        format!("{MISMATCH}; {SPENT}")
    }

    /// Ends the code as a handshake under it starts; false when another already took it.
    fn claim(&self, code: &PairingCode) -> bool {
        let mut live = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let held = live
            .as_ref()
            .is_some_and(|open| open.code == *code && !open.spent);
        if held {
            *live = None;
        }
        held
    }

    /// How long the daemon keeps waiting under `code`'s tag: until it pairs, expires or a newer
    /// code is minted, so a spent code can still say so to whoever comes next.
    pub fn left(&self, code: &PairingCode) -> Option<Duration> {
        let live = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        live.as_ref()
            .filter(|open| open.code == *code)
            .and_then(|open| CODE_LIFE.checked_sub(open.minted.elapsed()))
            .filter(|left| !left.is_zero())
    }

    /// For `yi daemon status`: the live code's state when wrong attempts spent it.
    pub fn note(&self) -> Option<&'static str> {
        let live = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        live.as_ref()
            .filter(|open| open.spent && open.minted.elapsed() < CODE_LIFE)
            .map(|_| SPENT)
    }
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
    if let Some(bytes) = FIXED.with(|pair| pair.get()[usize::from(host)].spake) {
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

/// The other side's SPAKE2 frame against ours; a wrong code agrees on a different key, which the
/// pre-shared key carries into the handshake's first message, where it fails.
fn finish(state: Spake2<Ed25519Group>, theirs: &[u8]) -> Result<[u8; 32], String> {
    let key = state
        .finish(theirs)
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
        return Err(format!("{RELAY_CUT}{}", heard(&frame)));
    }
    Ok(frame)
}

/// A frame the other side owes before pairing's message 1, which a real joiner sends at once.
async fn soon<R: AsyncRead + Unpin>(read: &mut R, what: &str) -> Result<Vec<u8>, String> {
    tokio::time::timeout(OPENER, recv(read))
        .await
        .map_err(|_| format!("no {what} in {} s", OPENER.as_secs()))?
}

/// The other side's words as a terminal may show them, cut at [`SAID`] characters.
fn heard(words: &[u8]) -> String {
    let text = String::from_utf8_lossy(words);
    let shown = || text.chars().filter(|&ch| yi_runtime::title::shown(ch));
    let kept: String = shown().take(SAID).collect();
    match shown().count() {
        all if all > SAID => format!("{kept} [… {SAID} of {all} characters shown, cap {SAID}]"),
        _ => kept,
    }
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

/// The host's last frame of a pairing: empty when it pinned the device, the reason when it did not.
async fn answer<S: AsyncRead + AsyncWrite + Unpin>(
    transport: &mut TransportState,
    stream: &mut S,
    text: &[u8],
) -> Result<(), String> {
    let mut buf = vec![0u8; FRAME];
    let len = transport
        .write_message(text, &mut buf)
        .map_err(|error| error.to_string())?;
    send(stream, buf.get(..len).unwrap_or_default()).await
}

fn remote(state: &HandshakeState) -> Result<NoiseKey, String> {
    let key = state
        .get_remote_static()
        .ok_or("the handshake named no key")?;
    <[u8; 32]>::try_from(key)
        .map(NoiseKey)
        .map_err(|_| "the other side's key is not 32 bytes".to_owned())
}

/// Which wait a connection came in on: a pairing code's public tag, or the host's own key.
#[derive(Clone, Copy)]
pub enum Slot<'a> {
    Pair(&'a Pairing, &'a PairingCode),
    Connect,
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
    slot: Slot<'_>,
    me: &PairHello,
) -> Result<Served, String>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let opener = soon(&mut stream, "opening frame").await?;
    let keys = keys(home, Side::Daemon)?;
    match (opener.split_first(), slot) {
        (Some((&OPEN_PAIR, [])), Slot::Pair(pairing, code)) => {
            if let Err(why) = paired(home) {
                return refuse(&mut stream, why).await;
            }
            if let Err(why) = pairing.check(code, false) {
                return refuse(&mut stream, why).await;
            }
            send(&mut stream, &[GO]).await?;
            let exchange = host_pairing(&mut stream, &keys, pairing, code, me);
            let (client, them, mut transport) =
                tokio::time::timeout(HANDSHAKE, exchange)
                    .await
                    .map_err(|_| "the pairing handshake took too long".to_owned())??;
            let mut list = paired(home)?;
            if list
                .clients
                .get(&them.name)
                .is_some_and(|held| held.key != client)
            {
                let why = format!(
                    "a device named {} is already paired; unpair it first or pair under another name",
                    them.name
                );
                answer(&mut transport, &mut stream, why.as_bytes()).await?;
                return Err(why);
            }
            let at = crate::daemon::now_ms();
            let entry = PairedClient {
                key: client,
                paired_ms: at,
                extra: Default::default(),
            };
            list.clients.insert(them.name.clone(), entry);
            save_paired(home, &list)?;
            answer(&mut transport, &mut stream, &[]).await?;
            Ok(Served::Paired(them.name))
        }
        (Some((&OPEN_CONNECT, key)), Slot::Connect) => {
            let Ok(key) = <[u8; 32]>::try_from(key).map(NoiseKey) else {
                return refuse(&mut stream, "a malformed key".to_owned()).await;
            };
            let list = match paired(home) {
                Ok(list) => list,
                Err(why) => return refuse(&mut stream, why).await,
            };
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
        (Some((&OPEN_PAIR, [])), Slot::Connect) => {
            let why = "this host pairs only under a code; run `yi daemon pair` on the host";
            refuse(&mut stream, why.to_owned()).await
        }
        (Some((&OPEN_CONNECT, _)), Slot::Pair(..)) => {
            let why = "a paired device connects under the host's own id, not a pairing code";
            refuse(&mut stream, why.to_owned()).await
        }
        _ => refuse(&mut stream, "an unknown opening frame".to_owned()).await,
    }
}

async fn refuse<S: AsyncWrite + Unpin>(stream: &mut S, why: String) -> Result<Served, String> {
    Err(tell(stream, why).await)
}

async fn tell<S: AsyncWrite + Unpin>(stream: &mut S, why: String) -> String {
    let _told = send(stream, &[[REFUSED].as_slice(), why.as_bytes()].concat()).await;
    why
}

async fn verdict<S: AsyncRead + Unpin>(stream: &mut S) -> Result<(), String> {
    let frame = recv(stream).await?;
    match frame.split_first() {
        Some((&GO, [])) => Ok(()),
        Some((&REFUSED, why)) => Err(format!("the host refused: {}", heard(why))),
        _ => Err("the host answered with an unknown frame".to_owned()),
    }
}

/// The host's half after its go: a joiner's SPAKE2 message is one guess, counted once it parses;
/// a first handshake message that fails is a wrong code, and the joiner is told the tries left.
async fn host_pairing<S: AsyncRead + AsyncWrite + Unpin>(
    stream: &mut S,
    keys: &KeyFile,
    pairing: &Pairing,
    code: &PairingCode,
    me: &PairHello,
) -> Result<(NoiseKey, PairHello, TransportState), String> {
    let theirs = soon(stream, "SPAKE2 message").await?;
    let (spake, mine) = spake(code, true);
    let counted = finish(spake, &theirs).and_then(|psk| Ok((psk, pairing.check(code, true)?)));
    let (psk, left) = match counted {
        Ok(counted) => counted,
        Err(why) => return Err(tell(stream, why).await),
    };
    send(stream, &mine).await?;
    let mut state = start(pairing_noise(keys, &psk)?, false)?;
    let first = soon(stream, "first handshake message").await?;
    let mut buf = vec![0u8; FRAME];
    if state.read_message(&first, &mut buf).is_err() {
        return Err(tell(stream, pairing.missed(code, left)).await);
    }
    if !pairing.claim(code) {
        let why = "no pairing code is open, or it was used; run `yi daemon pair` on the host for a new one";
        return Err(tell(stream, why.to_owned()).await);
    }
    handshake(&mut state, stream).await?;
    let client = remote(&state)?;
    let mut transport = state
        .into_transport_mode()
        .map_err(|error| error.to_string())?;
    say(&mut transport, stream, me).await?;
    let them = hear(&mut transport, stream).await?;
    Ok((client, them, transport))
}

fn pairing_noise<'a>(keys: &'a KeyFile, psk: &'a [u8; 32]) -> Result<Builder<'a>, String> {
    Ok(noise(PAIR)?
        .local_private_key(&keys.private.0)
        .psk(PSK_POSITION, psk)
        .prologue(PAIR_PROLOGUE))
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
    let joined = join_pairing(&mut stream, &keys, code, me);
    let (host, them) = tokio::time::timeout(HANDSHAKE, joined)
        .await
        .map_err(|_| "the pairing handshake took too long".to_owned())??;
    Ok((them, host))
}

/// The joiner's half: its SPAKE2 frame, the host's, then the handshake keyed by their result and
/// the hellos with the host's first; the joiner pins the host's key only once it has read that.
async fn join_pairing<S: AsyncRead + AsyncWrite + Unpin>(
    stream: &mut S,
    keys: &KeyFile,
    code: &PairingCode,
    me: &PairHello,
) -> Result<(NoiseKey, PairHello), String> {
    verdict(stream).await?;
    let (spake, mine) = spake(code, false);
    send(stream, &mine).await?;
    let theirs = recv(stream).await?;
    if let Some((&REFUSED, why)) = theirs.split_first() {
        return Err(format!("the host refused: {}", heard(why)));
    }
    let psk = finish(spake, &theirs)?;
    let mut state = start(pairing_noise(keys, &psk)?, true)?;
    let mut buf = vec![0u8; FRAME];
    let len = state
        .write_message(&[], &mut buf)
        .map_err(|error| error.to_string())?;
    send(stream, buf.get(..len).unwrap_or_default()).await?;
    let reply = recv(stream).await.map_err(|why| {
        if why.starts_with(RELAY_CUT) {
            why
        } else {
            MISMATCH.to_owned()
        }
    })?;
    // Incident: message 2 opens with a random key byte, so one pairing in 256 began with the
    // refusal byte and was read as a refusal; a refusal is only a frame that is not message 2.
    if state.read_message(&reply, &mut buf).is_err() {
        return Err(match reply.split_first() {
            Some((&REFUSED, why)) => heard(why),
            _ => MISMATCH.to_owned(),
        });
    }
    handshake(&mut state, stream).await?;
    let host = remote(&state)?;
    let mut transport = state
        .into_transport_mode()
        .map_err(|error| error.to_string())?;
    let them = hear(&mut transport, stream).await?;
    say(&mut transport, stream, me).await?;
    let frame = recv(stream).await?;
    let len = transport
        .read_message(&frame, &mut buf)
        .map_err(|_| "the pairing failed: the host's verdict did not decrypt".to_owned())?;
    match buf.get(..len).filter(|why| !why.is_empty()) {
        Some(why) => Err(format!(
            "the host refused: {}",
            String::from_utf8_lossy(why)
        )),
        None => Ok((host, them)),
    }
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
    let mut state = start(
        noise(KK)?
            .local_private_key(&keys.private.0)
            .remote_public_key(&host.0)
            .prologue(&[CONNECT_PROLOGUE, &keys.public.0].concat()),
        true,
    )?;
    let joined = async {
        verdict(&mut stream).await?;
        handshake(&mut state, &mut stream).await
    };
    tokio::time::timeout(HANDSHAKE, joined)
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

pub mod square;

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

    impl Pairing {
        fn live(&self) -> Option<PairingCode> {
            let live = self.0.lock().unwrap_or_else(PoisonError::into_inner);
            live.as_ref().map(|open| open.code.clone())
        }
    }

    /// Host "forge" and the laptop half over one in-memory pipe, as the relay joins them.
    async fn beside_host<L: std::future::Future>(
        host_home: &Path,
        slot: Slot<'_>,
        laptop: impl FnOnce(DuplexStream) -> L,
    ) -> (Result<Served, String>, L::Output) {
        let (host_end, laptop_end) = tokio::io::duplex(FRAME);
        let forge = named("forge");
        tokio::join!(host(host_end, host_home, slot, &forge), laptop(laptop_end))
    }

    /// Runs `before` once, ahead of the laptop's fifth frame: the hello the host waits on last.
    struct BeforeHello<F: FnMut() + Unpin> {
        inner: DuplexStream,
        writes: usize,
        before: Option<F>,
    }

    impl<F: FnMut() + Unpin> AsyncRead for BeforeHello<F> {
        fn poll_read(
            mut self: std::pin::Pin<&mut Self>,
            cx: &mut std::task::Context<'_>,
            buf: &mut tokio::io::ReadBuf<'_>,
        ) -> std::task::Poll<std::io::Result<()>> {
            std::pin::Pin::new(&mut self.inner).poll_read(cx, buf)
        }
    }

    impl<F: FnMut() + Unpin> AsyncWrite for BeforeHello<F> {
        fn poll_write(
            mut self: std::pin::Pin<&mut Self>,
            cx: &mut std::task::Context<'_>,
            buf: &[u8],
        ) -> std::task::Poll<std::io::Result<usize>> {
            if self.writes == 4
                && let Some(mut before) = self.before.take()
            {
                before();
            }
            let wrote = std::pin::Pin::new(&mut self.inner).poll_write(cx, buf);
            if matches!(wrote, std::task::Poll::Ready(Ok(_))) {
                self.writes = self.writes.saturating_add(1);
            }
            wrote
        }

        fn poll_flush(
            mut self: std::pin::Pin<&mut Self>,
            cx: &mut std::task::Context<'_>,
        ) -> std::task::Poll<std::io::Result<()>> {
            std::pin::Pin::new(&mut self.inner).poll_flush(cx)
        }

        fn poll_shutdown(
            mut self: std::pin::Pin<&mut Self>,
            cx: &mut std::task::Context<'_>,
        ) -> std::task::Poll<std::io::Result<()>> {
            std::pin::Pin::new(&mut self.inner).poll_shutdown(cx)
        }
    }

    #[tokio::test]
    async fn an_unpair_made_during_a_pairing_is_not_undone_by_its_save() -> TestResult {
        let (host_home, laptop_home) = (home("race-host")?, home("race-laptop")?);
        let desk = PairedClient {
            key: keys(&home("race-desk")?, Side::Client)?.public,
            paired_ms: 1,
            extra: Default::default(),
        };
        let mut list = paired(&host_home)?;
        list.clients.insert("desk".to_owned(), desk);
        save_paired(&host_home, &list)?;
        let pairing = Pairing::default();
        let code = pairing.mint()?;
        let (unpaired, laptop) = (host_home.clone(), named("laptop"));
        let hooked = |inner| BeforeHello {
            inner,
            writes: 0,
            before: Some(move || {
                let _gone = unpair(&unpaired, "desk");
            }),
        };
        let (served, joined) = beside_host(&host_home, Slot::Pair(&pairing, &code), |end| {
            pair(hooked(end), &laptop_home, &code, &laptop)
        })
        .await;
        assert!(matches!(served, Ok(Served::Paired(_))) && joined.is_ok());
        let names: Vec<String> = paired(&host_home)?.clients.into_keys().collect();
        assert_eq!(
            names,
            ["laptop"],
            "the pairing's save brought back an unpaired client"
        );
        Ok(())
    }

    async fn run_pairing(
        host_home: &Path,
        laptop_home: &Path,
        pairing: &Pairing,
        typed: &PairingCode,
    ) -> (
        Result<Served, String>,
        Result<(PairHello, NoiseKey), String>,
    ) {
        let laptop = named("laptop");
        let waits = pairing.live().unwrap_or_else(|| typed.clone());
        beside_host(host_home, Slot::Pair(pairing, &waits), |end| {
            pair(end, laptop_home, typed, &laptop)
        })
        .await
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
        let pinned = paired(&host_home)?
            .clients
            .get("laptop")
            .map(|client| client.key);
        assert_eq!(pinned, Some(keys(&laptop_home, Side::Client)?.public));
        Ok(())
    }

    #[tokio::test]
    async fn a_corrupt_pin_list_refuses_the_pairing_and_is_not_overwritten() -> TestResult {
        let (host_home, laptop_home) = (home("corrupt-host")?, home("corrupt-laptop")?);
        let path = paired_path(&host_home);
        std::fs::create_dir_all(host_home.join(".yi"))?;
        std::fs::write(&path, "{\"version\": 1, \"clients\": {\"desk\"")?;
        let pairing = Pairing::default();
        let code = pairing.mint()?;
        let (served, laptop) = run_pairing(&host_home, &laptop_home, &pairing, &code).await;
        assert!(
            served.is_err(),
            "the host paired over a list it could not read"
        );
        assert!(
            matches!(laptop, Err(ref why) if why.contains("paired.json")),
            "the laptop was not told why: {laptop:?}"
        );
        let host_key = keys(&host_home, Side::Daemon)?.public;
        let (_, joined) = beside_host(&host_home, Slot::Connect, |end| {
            connect(end, &laptop_home, &host_key)
        })
        .await;
        assert!(matches!(joined, Err(ref why) if why.contains("paired.json")));
        assert_eq!(
            std::fs::read_to_string(&path)?,
            "{\"version\": 1, \"clients\": {\"desk\""
        );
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
        assert!(paired(&host_home)?.clients.is_empty());
        Ok(())
    }

    /// A typed code, then a square code's secret: each refusal below holds for both.
    type Mint = fn(&Pairing) -> Result<PairingCode, String>;
    const MINTS: [Mint; 2] = [Pairing::mint, Pairing::mint_square];

    #[tokio::test]
    async fn an_expired_code_is_refused_with_its_reason() -> TestResult {
        let (host_home, laptop_home) = (home("expired-host")?, home("expired-laptop")?);
        for mint in MINTS {
            let pairing = Pairing::default();
            let code = mint(&pairing)?;
            let stale = Instant::now()
                .checked_sub(CODE_LIFE + Duration::from_secs(1))
                .ok_or("clock too young")?;
            pairing.open(code.clone(), stale);
            let (served, paired_with) =
                run_pairing(&host_home, &laptop_home, &pairing, &code).await;
            assert!(matches!(served, Err(ref why) if why.contains("expired")));
            assert!(
                matches!(paired_with, Err(ref why) if why.contains("the pairing code expired")),
                "{paired_with:?}"
            );
        }
        Ok(())
    }

    #[tokio::test]
    async fn a_code_pairs_once_and_its_second_use_is_refused() -> TestResult {
        let (host_home, laptop_home) = (home("twice-host")?, home("twice-laptop")?);
        for mint in MINTS {
            let pairing = Pairing::default();
            let code = mint(&pairing)?;
            let (first, _) = run_pairing(&host_home, &laptop_home, &pairing, &code).await;
            assert!(first.is_ok(), "{:?}", first.err());
            let (second, paired_with) =
                run_pairing(&host_home, &laptop_home, &pairing, &code).await;
            assert!(second.is_err(), "the same code paired twice");
            assert!(
                matches!(paired_with, Err(ref why) if why.contains("was used")),
                "{paired_with:?}"
            );
        }
        Ok(())
    }

    /// Dies when a second device pairing under a taken name silently replaces the first, which
    /// would hand the first device's name, and its push registrations, to a stranger's key.
    #[tokio::test]
    async fn a_second_device_under_a_taken_name_is_refused_and_the_first_stays() -> TestResult {
        let host_home = home("dup-host")?;
        let (first, second) = (home("dup-first")?, home("dup-second")?);
        let pairing = Pairing::default();
        let code = pairing.mint()?;
        let (served, _) = run_pairing(&host_home, &first, &pairing, &code).await;
        assert!(served.is_ok());
        let kept = paired(&host_home);
        let code = pairing.mint()?;
        let (served, paired_with) = run_pairing(&host_home, &second, &pairing, &code).await;
        let sentence =
            "a device named laptop is already paired; unpair it first or pair under another name";
        assert!(
            matches!(served, Err(ref why) if why == sentence),
            "{:?}",
            served.err()
        );
        assert!(
            matches!(paired_with, Err(ref why) if why.contains(sentence)),
            "{paired_with:?}"
        );
        assert_eq!(paired(&host_home), kept, "the first device was replaced");
        let code = pairing.mint()?;
        let (again, _) = run_pairing(&host_home, &first, &pairing, &code).await;
        assert!(again.is_ok(), "the same device could not pair again");
        Ok(())
    }

    #[tokio::test]
    async fn an_unpaired_key_is_refused_before_any_acp_byte_and_a_paired_one_carries_bytes()
    -> TestResult {
        let (host_home, laptop_home) = (home("kk-host")?, home("kk-laptop")?);
        let host_key = keys(&host_home, Side::Daemon)?.public;
        let pairing = Pairing::default();
        let (served, joined) = beside_host(&host_home, Slot::Connect, |end| {
            connect(end, &laptop_home, &host_key)
        })
        .await;
        assert!(
            matches!(served, Err(ref why) if why.contains("not paired")),
            "a stranger's key was admitted"
        );
        assert!(matches!(joined, Err(ref why) if why.contains("not paired with forge")));

        let code = pairing.mint()?;
        let (paired_now, _) = run_pairing(&host_home, &laptop_home, &pairing, &code).await;
        assert!(paired_now.is_ok());
        let (served, joined) = beside_host(&host_home, Slot::Connect, |end| {
            connect(end, &laptop_home, &host_key)
        })
        .await;
        let (Ok(Served::Admitted(name, mut at_host)), Ok(mut at_laptop)) = (served, joined) else {
            return Err("a paired key was refused".into());
        };
        assert_eq!(name, "laptop");
        at_laptop.write_all(b"{\"jsonrpc\":\"2.0\"}\n").await?;
        let mut line = [0u8; 18];
        at_host.read_exact(&mut line).await?;
        assert_eq!(&line, b"{\"jsonrpc\":\"2.0\"}\n");

        assert!(unpair(&host_home, "laptop")?);
        let (served, _) = beside_host(&host_home, Slot::Connect, |end| {
            connect(end, &laptop_home, &host_key)
        })
        .await;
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

    /// What the joiner was told on each of `count` wrong attempts.
    async fn wrong_attempts(
        host_home: &Path,
        laptop_home: &Path,
        pairing: &Pairing,
        count: u32,
    ) -> Result<Vec<String>, Box<dyn std::error::Error>> {
        let wrong = PairingCode::parse("7K4M-2P9R")?;
        let mut told = Vec::new();
        for _ in 0..count {
            let (served, paired_with) = run_pairing(host_home, laptop_home, pairing, &wrong).await;
            assert!(served.is_err(), "the host took a wrong code");
            told.push(
                paired_with
                    .err()
                    .ok_or("the joiner believed a wrong code")?,
            );
        }
        Ok(told)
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
    /// the 25 secret bits, or when the typist is not told how many tries are left.
    #[tokio::test]
    async fn wrong_attempts_up_to_the_cap_spend_the_code() -> TestResult {
        let (host_home, laptop_home) = (home("spent-host")?, home("spent-laptop")?);
        let (pairing, right) = (Pairing::default(), PairingCode::parse("7K4M-2P9Q")?);
        pairing.open(right.clone(), Instant::now());
        let told = wrong_attempts(&host_home, &laptop_home, &pairing, CODE_ATTEMPTS).await?;
        let spent = format!("the code did not match; {SPENT}");
        let want = [
            "the code did not match; 2 tries left",
            "the code did not match; 1 try left",
            spent.as_str(),
        ];
        assert_eq!(told, want);
        let (served, paired_with) = run_pairing(&host_home, &laptop_home, &pairing, &right).await;
        assert!(served.is_err(), "the right code paired after the cap");
        assert_eq!(
            paired_with.err(),
            Some(format!("the host refused: {SPENT}"))
        );
        assert_eq!(pairing.note(), Some(SPENT));
        assert!(paired(&host_home)?.clients.is_empty());
        Ok(())
    }

    /// The joiner's opener and then `then`, as a stranger sweeping the public tags sends it.
    async fn stranger(
        host_home: &Path,
        pairing: &Pairing,
        code: &PairingCode,
        then: &[u8],
    ) -> TestResult {
        let (host_end, mut stranger) = tokio::io::duplex(FRAME);
        let forge = named("forge");
        let served = host(host_end, host_home, Slot::Pair(pairing, code), &forge);
        let probe = async move {
            send(&mut stranger, &[OPEN_PAIR]).await?;
            let go = recv(&mut stranger).await?;
            if then.is_empty() {
                return Ok::<_, String>((go, None));
            }
            send(&mut stranger, then).await?;
            Ok((go, recv(&mut stranger).await?.first().copied()))
        };
        let (served, probed) = tokio::join!(served, probe);
        let (go, answer) = probed?;
        assert_eq!(go, [GO]);
        assert!(answer.is_none_or(|first| first == REFUSED), "{answer:?}");
        assert!(served.is_err());
        Ok(())
    }

    /// Dies when an opener that sends no SPAKE2 message, or a frame that is not one, counts as
    /// a guess: three one-byte openers spent a code in 0.05 s, and so did two garbage frames.
    #[tokio::test]
    async fn openers_that_send_nothing_spend_no_try() -> TestResult {
        let (host_home, laptop_home) = (home("idle-host")?, home("idle-laptop")?);
        let (pairing, right) = (Pairing::default(), PairingCode::parse("7K4M-2P9Q")?);
        pairing.open(right.clone(), Instant::now());
        let side_b = [[b'B'].as_slice(), &[0; 32]].concat();
        for then in [&[][..], &[], &[], &[0], &[b'A'; 5], &side_b] {
            stranger(&host_home, &pairing, &right, then).await?;
        }
        assert_eq!(pairing.check(&right, false), Ok(CODE_ATTEMPTS));
        let (served, _) = run_pairing(&host_home, &laptop_home, &pairing, &right).await;
        assert!(
            matches!(served, Ok(Served::Paired(_))),
            "{:?}",
            served.err()
        );
        Ok(())
    }

    /// Dies when a wait under an old code's tag spends a try of the code minted after it.
    #[tokio::test]
    async fn an_old_tags_wait_spends_no_try_of_a_newer_code() -> TestResult {
        let (host_home, laptop_home) = (home("old-host")?, home("old-laptop")?);
        let pairing = Pairing::default();
        let (old, new) = (
            PairingCode::parse("7K4M-2P9Q")?,
            PairingCode::parse("8ZZ1-0000")?,
        );
        pairing.open(new.clone(), Instant::now());
        let (host_end, laptop_end) = tokio::io::duplex(FRAME);
        let (forge, laptop) = (named("forge"), named("laptop"));
        let (served, paired_with) = tokio::join!(
            host(host_end, &host_home, Slot::Pair(&pairing, &old), &forge),
            pair(laptop_end, &laptop_home, &old, &laptop),
        );
        assert!(served.is_err() && paired_with.is_err());
        assert_eq!(pairing.check(&new, false), Ok(CODE_ATTEMPTS));
        Ok(())
    }

    /// Dies when two joiners holding the right code at once both pair: the code ends as the
    /// first handshake under it starts.
    #[tokio::test]
    async fn two_holders_of_the_right_code_cannot_both_pair() -> TestResult {
        let (host_home, laptop_home) = (home("twin-host")?, home("twin-laptop")?);
        let (pairing, right) = (Pairing::default(), PairingCode::parse("7K4M-2P9Q")?);
        pairing.open(right.clone(), Instant::now());
        let (first, second) = tokio::join!(
            run_pairing(&host_home, &laptop_home, &pairing, &right),
            run_pairing(&host_home, &laptop_home, &pairing, &right),
        );
        let paired = [first.0, second.0]
            .iter()
            .filter(|served| matches!(served, Ok(Served::Paired(_))))
            .count();
        assert_eq!(paired, 1, "{} joiners paired on one code", paired);
        Ok(())
    }

    /// Dies when a pairing opener on the host's own wait is served: that wait carries no code,
    /// so the refusal is all a stranger who learned the host's id may get there.
    #[tokio::test]
    async fn a_pairing_opener_on_the_hosts_own_wait_is_refused_by_name() -> TestResult {
        let (host_home, laptop_home) = (home("own-host")?, home("own-laptop")?);
        let (host_end, laptop_end) = tokio::io::duplex(FRAME);
        let (forge, laptop) = (named("forge"), named("laptop"));
        let code = PairingCode::parse("7K4M-2P9Q")?;
        let (served, paired_with) = tokio::join!(
            host(host_end, &host_home, Slot::Connect, &forge),
            pair(laptop_end, &laptop_home, &code, &laptop),
        );
        assert!(served.is_err());
        assert_eq!(
            paired_with.err(),
            Some("the host refused: this host pairs only under a code; run `yi daemon pair` on the host".to_owned())
        );
        Ok(())
    }

    /// Dies when a peer that never sends its opener holds the host past [`OPENER`], or when a
    /// joiner just inside it is turned away.
    #[tokio::test(start_paused = true)]
    async fn an_opener_inside_the_limit_is_served_and_silence_ends_at_the_limit() -> TestResult {
        let (host_home, laptop_home) = (home("opener-host")?, home("opener-laptop")?);
        let pairing = Pairing::default();
        let code = pairing.mint()?;
        let (forge, laptop) = (named("forge"), named("laptop"));
        let (host_end, laptop_end) = tokio::io::duplex(FRAME);
        let late = async {
            tokio::time::sleep(OPENER - Duration::from_millis(1)).await;
            pair(laptop_end, &laptop_home, &code, &laptop).await
        };
        let (served, _) = tokio::join!(
            host(host_end, &host_home, Slot::Pair(&pairing, &code), &forge),
            late,
        );
        assert!(
            matches!(served, Ok(Served::Paired(_))),
            "{:?}",
            served.err()
        );
        let code = pairing.mint()?;
        let (host_end, _silent) = tokio::io::duplex(FRAME);
        let began = tokio::time::Instant::now();
        let served = host(host_end, &host_home, Slot::Pair(&pairing, &code), &forge).await;
        assert_eq!(began.elapsed(), OPENER);
        assert_eq!(served.err(), Some("no opening frame in 5 s".to_owned()));
        Ok(())
    }

    /// Dies when `yi host connect` waits without limit for a host that never gives its verdict.
    #[tokio::test(start_paused = true)]
    async fn a_connect_with_no_verdict_ends_at_the_handshake_limit() -> TestResult {
        let laptop_home = home("verdict-laptop")?;
        let (_mute, laptop_end) = tokio::io::duplex(FRAME);
        let host_key = NoiseKey([9; 32]);
        let joined =
            tokio::time::timeout(HANDSHAKE * 4, connect(laptop_end, &laptop_home, &host_key))
                .await
                .map_err(|_| "connect was still waiting at four times the handshake limit")?;
        assert_eq!(
            joined.err(),
            Some("the connection handshake took too long".to_owned())
        );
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
                host(stall, &host_home, Slot::Pair(&pairing, &code), &forge),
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

    /// Dies when one byte, or a SPAKE2 message, then silence holds the host past [`OPENER`]:
    /// `01` then nothing held it for the whole 30 s handshake limit with no try spent.
    #[tokio::test(start_paused = true)]
    async fn each_frame_before_message_one_is_awaited_only_up_to_the_opener_limit() -> TestResult {
        let host_home = home("soon-host")?;
        let (pairing, forge) = (Pairing::default(), named("forge"));
        let inside = OPENER - Duration::from_millis(1);
        for (guess, cut) in [(false, "SPAKE2 message"), (true, "first handshake message")] {
            let code = pairing.mint()?;
            let (host_end, mut stranger) = tokio::io::duplex(FRAME);
            let began = tokio::time::Instant::now();
            let probe = async {
                send(&mut stranger, &[OPEN_PAIR]).await?;
                recv(&mut stranger).await?;
                if guess {
                    tokio::time::sleep(inside).await;
                    send(&mut stranger, &spake(&code, false).1).await?;
                    let theirs = recv(&mut stranger).await?;
                    assert_eq!(
                        theirs.first(),
                        Some(&b'B'),
                        "a SPAKE2 message inside the limit was refused"
                    );
                }
                Ok::<_, String>(stranger)
            };
            let slot = Slot::Pair(&pairing, &code);
            let (served, open) = tokio::join!(host(host_end, &host_home, slot, &forge), probe);
            let _open = open?;
            assert_eq!(served.err(), Some(format!("no {cut} in 5 s")));
            let waited = if guess { inside + OPENER } else { OPENER };
            assert_eq!(began.elapsed(), waited);
        }
        Ok(())
    }

    /// Dies when a host's refusal reaches the typist's terminal raw: an ESC sequence in one
    /// recoloured the terminal, and a stranger at the relay chooses those words.
    #[tokio::test]
    async fn a_refusal_reaches_the_typist_without_control_characters_and_cut_by_name() -> TestResult
    {
        let laptop_home = home("esc-laptop")?;
        let (mut fake, laptop_end) = tokio::io::duplex(FRAME);
        let words = format!("run \x1b[31mthis\x1b[0m\u{202e}{}", "x".repeat(300));
        let fake_host = async {
            recv(&mut fake).await?;
            send(
                &mut fake,
                &[[REFUSED].as_slice(), words.as_bytes()].concat(),
            )
            .await?;
            Ok::<_, String>(fake)
        };
        let code = PairingCode::parse("7K4M-2P9Q")?;
        let laptop = named("laptop");
        let joiner = pair(laptop_end, &laptop_home, &code, &laptop);
        let (said, open) = tokio::join!(joiner, fake_host);
        let _open = open?;
        let clean = format!("run [31mthis[0m{}", "x".repeat(300));
        let (shown, all): (String, _) = (clean.chars().take(SAID).collect(), clean.chars().count());
        let cut = format!("[… {SAID} of {all} characters shown, cap {SAID}]");
        assert_eq!(said.err(), Some(format!("the host refused: {shown} {cut}")));
        Ok(())
    }

    /// Dies when the joiner reads a message 2 that opens with the refusal byte as a refusal:
    /// that byte is a random key's, so one pairing in 256 failed with garbage for words.
    #[tokio::test]
    async fn a_message_two_that_opens_with_the_refusal_byte_still_pairs() -> TestResult {
        let (host_home, laptop_home) = (home("one-host")?, home("one-laptop")?);
        let mut ephemeral = [0u8; 32];
        // X25519 of this key begins 01, per pairing-channel-v4-source/noise_ref.py.
        (ephemeral[0], ephemeral[1]) = (0xc8, 0x08);
        let host = Draws {
            ephemeral: Some(ephemeral),
            spake: None,
        };
        FIXED.with(|pair| pair.set([Draws::default(), host]));
        let pairing = Pairing::default();
        let code = pairing.mint()?;
        let (served, paired_with) = run_pairing(&host_home, &laptop_home, &pairing, &code).await;
        FIXED.with(|pair| pair.set(Default::default()));
        assert!(paired_with.is_ok(), "{:?}", paired_with.err());
        assert!(
            matches!(served, Ok(Served::Paired(_))),
            "{:?}",
            served.err()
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
