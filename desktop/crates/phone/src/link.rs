//! The phone's half of the pairing channel, blocking: the relay's join line, the two-byte
//! frames, the pairing and connect Noise exchanges, and a link whose stream is the opened bytes.

use std::io::{self, ErrorKind, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpStream, ToSocketAddrs};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use hkdf::Hkdf;
use sha2::Sha256;
use snow::{Builder, HandshakeState, TransportState};
use spake2::{Ed25519Group, Identity, Password, Spake2};
use yd_core::address::uri::hidden;
use yd_core::wire::client::{Link, Stream};
use yd_core::wire::event::Down;
use yi_types::pairing::{NoiseKey, PairHello, PairingCode};
use yi_types::pairing_wire as wire;
use zeroize::Zeroizing;

#[cfg(test)]
pub(crate) mod tests;

/// How a test fixes what the app draws at random: the Noise ephemeral key, the SPAKE2 input.
type Fixed<'a> = (Option<&'a [u8; 32]>, Option<&'a [u8; 64]>);

/// The longest one attempt waits to reach the relay, and then for each answer of an exchange.
const DIAL: Duration = Duration::from_secs(10);
const ANSWER: Duration = Duration::from_secs(30);
/// How long a first pairing keeps trying while iOS asks whether Yi may use the local network.
const ASKED: Duration = Duration::from_millis(if cfg!(test) { 600 } else { 15_000 });
/// The wire client sets no limit on a write, so a stalled relay ends one here.
const WRITE: Duration = Duration::from_secs(10);
/// The most plain bytes one Noise message carries: a frame less its tag.
const PIECE: usize = wire::FRAME_MAX - wire::TAG_LEN;
/// The relay's answer to the join line is a word or a short refusal.
const LINE_MAX: usize = 512;
/// The most characters of a refusal or a name kept for the screen.
const SAID_MAX: usize = 400;
const NAME_MAX: usize = 64;
/// What an empty frame means, in the words Yi's own client says it with.
const RELAY_CUT: &str = "the relay cut the connection: ";

/// This device's long-lived key pair. The private half is shown to nothing but the exchange.
#[derive(Clone)]
pub struct Keys {
    pub public: NoiseKey,
    /// Wiped when dropped. The Noise library keeps a copy of its own for an exchange's length.
    private: Zeroizing<[u8; 32]>,
}

impl Keys {
    pub fn make() -> Result<Self, String> {
        let made = noise(wire::NOISE_CONNECT)?
            .generate_keypair()
            .map_err(|error| error.to_string())?;
        let secret = Zeroizing::new([made.private.as_slice(), &made.public].concat());
        Self::from_secret(&secret)
            .ok_or_else(|| "the Noise library made a key that is not 32 bytes".to_owned())
    }

    /// The pair from what [`Keys::secret`] gave: the private key, then the public one.
    pub fn from_secret(bytes: &[u8]) -> Option<Self> {
        let (private, public) = bytes.split_at_checked(32)?;
        Some(Self {
            public: NoiseKey(public.try_into().ok()?),
            private: Zeroizing::new(private.try_into().ok()?),
        })
    }

    /// The 64 bytes the Keychain keeps.
    pub fn secret(&self) -> Zeroizing<[u8; 64]> {
        let mut out = Zeroizing::new([0u8; 64]);
        let (private, public) = out.split_at_mut(32);
        private.copy_from_slice(self.private.as_slice());
        public.copy_from_slice(&self.public.0);
        out
    }
}

/// The relay id a host waits under for a code: made from the code's public tag alone, its first
/// characters, so the relay learns nothing that helps it guess the rest.
pub fn relay_id(code: &PairingCode) -> Result<String, String> {
    Ok(NoiseKey(expand(code.tag().as_bytes(), wire::HKDF_INFO_RENDEZVOUS)?).hex())
}

/// HKDF-SHA256 under the channel's salt: the one derivation both the relay id and the key use.
fn expand(secret: &[u8], info: &[u8]) -> Result<[u8; 32], String> {
    let mut out = [0u8; 32];
    Hkdf::<Sha256>::new(Some(wire::HKDF_SALT), secret)
        .expand(info, &mut out)
        .map_err(|_| "HKDF refused a 32-byte key".to_owned())?;
    Ok(out)
}

/// The joiner's SPAKE2 state and its frame to send. `fixed` is a test's random input, so a
/// recorded pairing replays byte for byte; the app passes none and draws its own.
fn spake_start(code: &PairingCode, fixed: Option<&[u8; 64]>) -> (Spake2<Ed25519Group>, Vec<u8>) {
    let password = Password::new(code.as_str());
    let joiner = Identity::new(wire::SPAKE2_ID_JOINER);
    let host = Identity::new(wire::SPAKE2_ID_HOST);
    #[cfg(test)]
    if let Some(random) = fixed {
        return Spake2::start_a_with_rng(&password, &joiner, &host, tests::Fixed(*random));
    }
    #[cfg(not(test))]
    let _ = fixed;
    Spake2::start_a(&password, &joiner, &host)
}

/// Invariant: the only place the code's secret becomes the key the handshake is mixed with. A
/// wrong code agrees on another key here without error; the host's first answer then says so.
fn spake_end(state: Spake2<Ed25519Group>, theirs: &[u8]) -> Result<Zeroizing<[u8; 32]>, String> {
    let agreed = Zeroizing::new(
        state
            .finish(theirs)
            .map_err(|error| format!("the pairing exchange failed: {error}"))?,
    );
    Ok(Zeroizing::new(expand(&agreed, wire::HKDF_INFO_PSK)?))
}

fn noise<'a>(pattern: &str) -> Result<Builder<'a>, String> {
    let params = pattern
        .parse()
        .map_err(|error| format!("{pattern}: {error:?}"))?;
    Ok(Builder::new(params))
}

/// Text from the relay or a host, for the screen: no control character, none that hides ink
/// or turns the line, and at most `max` characters.
pub(crate) fn words(bytes: &[u8], max: usize) -> String {
    let text = String::from_utf8_lossy(bytes);
    let mut clean = text.chars().filter(|c| !c.is_control() && !hidden(*c));
    let mut said: String = clean.by_ref().take(max).collect();
    if clean.next().is_some() {
        said.push('…');
    }
    said
}

/// One frame out: its length, then its bytes, in one write.
fn send(to: &mut impl Write, body: &[u8]) -> io::Result<()> {
    let len = u16::try_from(body.len())
        .map_err(|_| io::Error::other(format!("a frame of {} bytes", body.len())))?;
    to.write_all(&[len.to_be_bytes().as_slice(), body].concat())?;
    to.flush()
}

/// Incident: the relay speaks too, an empty frame then its reason; read as a sealed frame it
/// fails to open and says nothing. None is the stream ended between frames.
fn recv(from: &mut impl Read) -> io::Result<Option<Vec<u8>>> {
    let mut len = [0u8; 2];
    match fill(from, &mut len)? {
        0 => return Ok(None),
        2 => {}
        _ => return Err(cut(false)),
    }
    let relay = len == wire::RELAY_FRAME_MARK;
    if relay && fill(from, &mut len)? != len.len() {
        return Err(cut(true));
    }
    let mut body = vec![0u8; usize::from(u16::from_be_bytes(len))];
    if fill(from, &mut body)? != body.len() {
        return Err(cut(relay));
    }
    if relay {
        let why = words(&body, SAID_MAX);
        return Err(io::Error::other(format!("{RELAY_CUT}{why}")));
    }
    Ok(Some(body))
}

/// Reads until `buf` is full or the stream ends, and says how many bytes came.
fn fill(from: &mut impl Read, buf: &mut [u8]) -> io::Result<usize> {
    let mut at = 0usize;
    while let Some(rest) = buf.get_mut(at..).filter(|rest| !rest.is_empty()) {
        match from.read(rest) {
            Ok(0) => break,
            Ok(n) => at = at.saturating_add(n),
            Err(error) if error.kind() == ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
    Ok(at)
}

/// Incident: a frame cut short read as the host hanging up, and a cut relay notice as no notice.
fn cut(relay: bool) -> io::Error {
    let said = match relay {
        true => format!("{RELAY_CUT}its reason was cut short"),
        false => "the connection was cut inside a frame".to_owned(),
    };
    io::Error::new(ErrorKind::InvalidData, said)
}

/// One frame of an exchange, where the stream ending is the host gone.
fn frame(from: &mut impl Read) -> io::Result<Vec<u8>> {
    recv(from)?.ok_or_else(|| ErrorKind::UnexpectedEof.into())
}

/// Why an exchange stopped. A refusal is the host's answer and stands until the person asks
/// again; anything else is the road, and the next attempt may pass.
#[derive(Debug, PartialEq, Eq)]
enum Stop {
    Lost(String),
    Refused(String),
}

impl Stop {
    fn said(self) -> String {
        match self {
            Self::Lost(said) | Self::Refused(said) => said,
        }
    }
}

impl std::fmt::Display for Stop {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Lost(said) | Self::Refused(said) => f.write_str(said),
        }
    }
}

impl std::error::Error for Stop {}

impl From<String> for Stop {
    fn from(said: String) -> Self {
        Self::Lost(said)
    }
}

impl From<&str> for Stop {
    fn from(said: &str) -> Self {
        Self::Lost(said.to_owned())
    }
}

/// Why an exchange stopped, for the screen.
fn heard(error: io::Error) -> String {
    match error.kind() {
        ErrorKind::UnexpectedEof => "the host closed the connection".to_owned(),
        ErrorKind::WouldBlock | ErrorKind::TimedOut => {
            format!("no answer in {} s", ANSWER.as_secs())
        }
        _ => error.to_string(),
    }
}

/// The first of `addresses` that answers. Incident: only a name's first was tried, and a phone
/// still asking about the local network fails every connect at once, so `wait` outlasts that.
fn reach<T>(
    addresses: &[SocketAddr],
    wait: Duration,
    connect: impl Fn(&SocketAddr) -> io::Result<T>,
) -> io::Result<T> {
    let begun = Instant::now();
    loop {
        let mut failed = io::Error::from(ErrorKind::AddrNotAvailable);
        for address in addresses {
            match connect(address) {
                Ok(open) => return Ok(open),
                Err(_) if failed.kind() == ErrorKind::HostUnreachable => {}
                Err(error) => failed = error,
            }
        }
        if failed.kind() != ErrorKind::HostUnreachable || begun.elapsed() >= wait {
            return Err(failed);
        }
        std::thread::sleep(Duration::from_millis(250).min(wait));
    }
}

/// An error's words for a relay that could not be reached.
fn unreachable(relay: &str) -> impl Fn(io::Error) -> String + Copy {
    move |error| format!("cannot reach the relay at {relay}: {error}")
}

/// Opens the relay for `purpose`. iOS asks about the local network at a first pairing, so only
/// that waits for the answer, and only its failure names the switch: a no and no route look alike.
fn open<T>(
    relay: &str,
    purpose: &str,
    connect: impl Fn(&SocketAddr) -> io::Result<T>,
) -> Result<T, String> {
    let unreachable = unreachable(relay);
    let found: Vec<_> = relay.to_socket_addrs().map_err(unreachable)?.collect();
    if found.is_empty() {
        return Err(format!("the relay address {relay} names no machine"));
    }
    if purpose != wire::JOIN_PURPOSE_PAIR {
        return reach(&found, Duration::ZERO, connect).map_err(unreachable);
    }
    reach(&found, ASKED, connect).map_err(|error| match error.kind() {
        ErrorKind::HostUnreachable => format!(
            "{}; check that this phone is on the host's Wi-Fi and that Settings, Privacy & Security, Local Network lets Yi in",
            unreachable(error)
        ),
        _ => unreachable(error),
    })
}

/// Joins `id` at the relay as the peer. The relay answers at once: a host is waiting, or none is.
fn dial(relay: &str, purpose: &str, id: &str) -> Result<TcpStream, String> {
    let unreachable = unreachable(relay);
    let mut tcp = open(relay, purpose, |address| {
        TcpStream::connect_timeout(address, DIAL)
    })?;
    let ready = tcp
        .set_read_timeout(Some(ANSWER))
        .and_then(|()| tcp.set_write_timeout(Some(WRITE)))
        .and_then(|()| tcp.set_nodelay(true));
    ready.map_err(unreachable)?;
    let line = wire::join_line(wire::JOIN_ROLE_PEER, purpose, id);
    tcp.write_all(line.as_bytes()).map_err(unreachable)?;
    // A byte at a time: the host's first frame follows the line at once.
    let mut answer = Vec::new();
    loop {
        let mut byte = [0u8; 1];
        tcp.read_exact(&mut byte)
            .map_err(|_| format!("the relay at {relay} closed the connection"))?;
        if byte == *b"\n" {
            break;
        }
        if answer.len() >= LINE_MAX {
            return Err(format!("the relay's answer passed {LINE_MAX} bytes"));
        }
        answer.extend_from_slice(&byte);
    }
    let answer = words(&answer, SAID_MAX);
    match answer.strip_prefix(wire::JOIN_REFUSED_PREFIX) {
        _ if answer == wire::JOIN_OK => Ok(tcp),
        Some(why) => Err(format!("the relay at {relay} refused: {why}")),
        None => Err(format!("the relay at {relay} answered `{answer}`")),
    }
}

/// The host's answer to the opening frame: go, or its refusal in its own words.
fn verdict(stream: &mut impl Read) -> Result<(), Stop> {
    let frame = frame(stream).map_err(heard)?;
    match frame.split_first() {
        Some((&wire::VERDICT_GO, [])) => Ok(()),
        Some((&wire::VERDICT_REFUSED, why)) => Err(Stop::Refused(words(why, SAID_MAX))),
        _ => Err("the host answered with an unknown frame".into()),
    }
}

/// Runs the initiator's side of a Noise pattern. `fixed` is a test's ephemeral key, so a
/// recorded exchange replays byte for byte; the app passes none and draws its own.
fn shake<S: Read + Write>(
    builder: Builder<'_>,
    fixed: Option<&[u8; 32]>,
    stream: &mut S,
    unopened: &str,
) -> Result<HandshakeState, Stop> {
    let builder = match fixed {
        Some(key) => builder.fixed_ephemeral_key_for_testing_only(key),
        None => builder,
    };
    let mut state = builder
        .build_initiator()
        .map_err(|error| error.to_string())?;
    let mut buf = vec![0u8; wire::FRAME_MAX];
    while !state.is_handshake_finished() {
        if state.is_my_turn() {
            let len = state
                .write_message(&[], &mut buf)
                .map_err(|error| error.to_string())?;
            send(stream, buf.get(..len).unwrap_or_default()).map_err(heard)?;
        } else {
            let frame = frame(stream).map_err(heard)?;
            // Invariant: tried as a message first, since one may begin with the refusal's byte.
            if state.read_message(&frame, &mut buf).is_err() {
                return Err(Stop::Refused(match frame.split_first() {
                    Some((&wire::VERDICT_REFUSED, why)) => words(why, SAID_MAX),
                    _ => unopened.to_owned(),
                }));
            }
        }
    }
    Ok(state)
}

/// The pairing exchange over a stream the relay joined: what the host says of itself, and the
/// key every later connection must prove, pinned only once the host's hello is read.
fn pair_over<S: Read + Write>(
    stream: &mut S,
    keys: &Keys,
    code: &PairingCode,
    me: &PairHello,
    fixed: Fixed<'_>,
) -> Result<(PairHello, NoiseKey, Kept), Stop> {
    // At once: the host waits five seconds for the opener.
    send(stream, &[wire::OPEN_PAIR]).map_err(heard)?;
    verdict(stream)?;
    let (spake, mine) = spake_start(code, fixed.1);
    send(stream, &mine).map_err(heard)?;
    let theirs = frame(stream).map_err(heard)?;
    // The host's SPAKE2 frame begins with its side's letter, never with the refusal's byte.
    if let Some((&wire::VERDICT_REFUSED, why)) = theirs.split_first() {
        return Err(Stop::Refused(words(why, SAID_MAX)));
    }
    let psk = spake_end(spake, &theirs)?;
    let builder = noise(wire::NOISE_PAIR)?
        .local_private_key(keys.private.as_slice())
        .psk(wire::PSK_POSITION, psk.as_slice())
        .prologue(wire::PAIR_PROLOGUE);
    let mismatch = "the code did not match what the host holds";
    let state = shake(builder, fixed.0, stream, mismatch)?;
    let host = state
        .get_remote_static()
        .and_then(|key| <[u8; 32]>::try_from(key).ok())
        .map(NoiseKey)
        .ok_or("the handshake named no host key")?;
    let mut sealed = state
        .into_transport_mode()
        .map_err(|error| error.to_string())?;
    let mut buf = vec![0u8; wire::FRAME_MAX];
    let unopened = "the pairing failed: a frame from the host did not open";
    let frame = frame(stream).map_err(heard)?;
    let len = (sealed.read_message(&frame, &mut buf)).map_err(|_| unopened)?;
    let mut them: PairHello = serde_json::from_slice(buf.get(..len).unwrap_or_default())
        .map_err(|error| format!("the host's hello is not one: {error}"))?;
    them.name = words(them.name.as_bytes(), NAME_MAX);
    if them.name.is_empty() {
        return Err("the host gave no name".into());
    }
    let text = serde_json::to_vec(me).map_err(|error| error.to_string())?;
    let len = sealed
        .write_message(&text, &mut buf)
        .map_err(|error| error.to_string())?;
    send(stream, buf.get(..len).unwrap_or_default()).map_err(heard)?;
    // The host's last word: empty is paired, else why not. A host older than that frame hangs up.
    let Some(last) = recv(stream).map_err(heard)? else {
        return Ok((them, host, Kept::Unsaid));
    };
    let len = (sealed.read_message(&last, &mut buf)).map_err(|_| unopened)?;
    match buf.get(..len).unwrap_or_default() {
        [] => Ok((them, host, Kept::Said)),
        why => Err(Stop::Refused(words(why, SAID_MAX))),
    }
}

/// The connect exchange between pinned keys; what comes back seals and opens the ACP bytes.
fn connect_over<S: Read + Write>(
    stream: &mut S,
    keys: &Keys,
    host: &NoiseKey,
    fixed: Option<&[u8; 32]>,
) -> Result<TransportState, Stop> {
    let opening = [[wire::OPEN_CONNECT].as_slice(), &keys.public.0].concat();
    send(stream, &opening).map_err(heard)?;
    verdict(stream)?;
    let prologue = [wire::CONNECT_PROLOGUE, &keys.public.0].concat();
    let builder = noise(wire::NOISE_CONNECT)?
        .local_private_key(keys.private.as_slice())
        .remote_public_key(&host.0)
        .prologue(&prologue);
    // Pinned keys that no longer agree: the host was set up again, or the frames were changed.
    let changed = "the host's key changed, or the connection was damaged";
    let state = shake(builder, fixed, stream, changed)?;
    Ok(state
        .into_transport_mode()
        .map_err(|error| error.to_string())?)
}

/// Pairs with the host waiting under `code` at `relay`. Blocks for the dial and the exchange:
/// call it on a worker thread.
pub fn pair(
    relay: &str,
    code: &PairingCode,
    keys: &Keys,
    me: &PairHello,
) -> Result<(PairHello, NoiseKey), String> {
    let mut tcp = dial(relay, wire::JOIN_PURPOSE_PAIR, &relay_id(code)?)?;
    let (them, host, kept) =
        pair_over(&mut tcp, keys, code, me, (None, None)).map_err(Stop::said)?;
    drop(tcp);
    // Incident: a host that could not write its list hung up as a paired one does; the phone
    // saved it, the first connect was refused, and the code was already spent.
    if kept == Kept::Unsaid {
        let proved = dial(
            relay,
            wire::JOIN_PURPOSE_CONNECT,
            &wire::host_rendezvous(&host),
        )
        .map_err(Stop::Lost)
        .and_then(|mut tcp| connect_over(&mut tcp, keys, &host, None));
        match proved {
            Ok(_) => {}
            Err(Stop::Refused(_)) => {
                let kept_none = "the host did not keep this pairing; get a new code on the host";
                return Err(kept_none.to_owned());
            }
            // Invariant: only a proved pairing is saved, and a host out of reach proves nothing.
            Err(Stop::Lost(_)) => {
                let name = &them.name;
                return Err(format!(
                    "Couldn't confirm the pairing with {name}; pair again with a new code"
                ));
            }
        }
    }
    Ok((them, host))
}

/// Whether the host ended a pairing with its last word, or hung up as an older host does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kept {
    Said,
    Unsaid,
}

type Sealed = Arc<Mutex<TransportState>>;

fn poisoned<T>(_: T) -> io::Error {
    io::Error::other("the channel's state was lost")
}

/// The reading half: sealed frames in, the host's plain bytes out.
struct Opener<R> {
    from: R,
    noise: Sealed,
    plain: Vec<u8>,
    at: usize,
}

impl<R: Read> Read for Opener<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        while self.at >= self.plain.len() {
            let Some(frame) = recv(&mut self.from)? else {
                return Ok(0);
            };
            self.plain.resize(wire::FRAME_MAX, 0);
            let mut noise = self.noise.lock().map_err(poisoned)?;
            let len = noise.read_message(&frame, &mut self.plain).map_err(|_| {
                io::Error::new(ErrorKind::InvalidData, "a frame from the host did not open")
            })?;
            self.plain.truncate(len);
            self.at = 0;
        }
        let rest = self.plain.get(self.at..).unwrap_or_default();
        let n = rest.len().min(buf.len());
        for (to, from) in buf.iter_mut().zip(rest) {
            *to = *from;
        }
        self.at = self.at.saturating_add(n);
        Ok(n)
    }
}

/// The writing half: plain bytes cut into pieces of at most [`PIECE`], one sealed frame each.
/// Pieces do not follow lines; the host joins them again.
struct Sealer<W> {
    to: W,
    noise: Sealed,
    sealed: Vec<u8>,
}

impl<W: Write> Write for Sealer<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.sealed.resize(wire::FRAME_MAX, 0);
        for piece in buf.chunks(PIECE) {
            let len = (self.noise.lock().map_err(poisoned)?)
                .write_message(piece, &mut self.sealed)
                .map_err(|error| io::Error::other(error.to_string()))?;
            send(&mut self.to, self.sealed.get(..len).unwrap_or_default())?;
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.to.flush()
    }
}

fn halves<R: Read, W: Write>(from: R, to: W, noise: TransportState) -> (Opener<R>, Sealer<W>) {
    let noise = Arc::new(Mutex::new(noise));
    let opener = Opener {
        from,
        noise: Arc::clone(&noise),
        plain: Vec::new(),
        at: 0,
    };
    let sealed = Vec::new();
    (opener, Sealer { to, noise, sealed })
}

/// Reads this device's keys; called on the wire client's thread, since the Keychain blocks.
pub type KeySource = Arc<dyn Fn() -> Result<Keys, String> + Send + Sync>;

/// A paired host reached through the relay: each open is a join and a connect exchange.
pub struct NoiseLink {
    relay: String,
    /// The name the host gave when it paired.
    name: String,
    key: NoiseKey,
    keys: KeySource,
    /// What the host refused this device with; set, the link no longer dials.
    refused: Refusal,
}

/// A link's standing refusal, read by the screen that says what to do about one.
pub type Refusal = Arc<Mutex<Option<String>>>;

impl NoiseLink {
    pub fn new(relay: String, name: String, key: NoiseKey, keys: KeySource) -> Self {
        Self {
            relay,
            name,
            key,
            keys,
            refused: Refusal::default(),
        }
    }

    pub fn refusal(&self) -> Refusal {
        Arc::clone(&self.refused)
    }

    fn opened(&self) -> Result<Stream, Stop> {
        let keys = (self.keys)()?;
        let id = wire::host_rendezvous(&self.key);
        let mut tcp = dial(&self.relay, wire::JOIN_PURPOSE_CONNECT, &id)?;
        let noise = connect_over(&mut tcp, &keys, &self.key, None)?;
        // The reader parks until the host speaks; `close` is what ends it.
        let split = tcp.set_read_timeout(None).and_then(|()| {
            let (read, shut) = (tcp.try_clone()?, tcp.try_clone()?);
            Ok((read, shut))
        });
        let (read, shut) = split.map_err(|error| error.to_string())?;
        let (read, write) = halves(read, tcp, noise);
        Ok(Stream {
            read: Box::new(read),
            write: Box::new(write),
            close: Arc::new(move || {
                shut.shutdown(Shutdown::Both).ok();
            }),
        })
    }
}

impl Link for NoiseLink {
    /// Incident: the wire client opens again within 2 s for as long as a link is down, and each
    /// dial takes the host's one waiting place at the relay, so a refused phone shut others out.
    fn open(&mut self) -> Result<Stream, Down> {
        let lost = |_| Down::Closed("the link's state was lost".to_owned());
        if let Some(why) = self.refused.lock().map_err(lost)?.as_ref() {
            return Err(Down::Closed(why.clone()));
        }
        let opened = self.opened();
        if let Err(Stop::Refused(why)) = &opened {
            *self.refused.lock().map_err(lost)? = Some(why.clone());
        }
        opened.map_err(|stop| Down::Closed(stop.said()))
    }

    fn far(&self) -> Option<String> {
        Some(self.name.clone())
    }
}
