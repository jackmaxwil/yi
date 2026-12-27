//! The channel against a fixture computed by code that shares none with Yi, and against hosts
//! played here with the libraries alone: counters, the piece limit, the relay's notice, refusals.

use std::error::Error;
use std::io::{BufRead, BufReader, Cursor};
use std::net::{TcpListener, TcpStream};
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender};
use std::thread::JoinHandle;

use serde_json::Value;

use super::*;

type Check = Result<(), Box<dyn Error>>;

/// One pairing and one connect with every random input fixed; its note says who computed it.
const FIXTURE: &str =
    include_str!("../../../../../crates/types/tests/fixtures/pairing-channel-v4.json");
const SQUARE: &str =
    include_str!("../../../../../crates/types/tests/fixtures/pairing-channel-v5.json");
const HOST_HELLO: &str = r#"{"name":"forge","os":"linux","arch":"x86_64"}"#;

/// A test's SPAKE2 input in place of the system's random bytes.
pub(crate) struct Fixed(pub(crate) [u8; 64]);

impl rand_core::RngCore for Fixed {
    fn next_u32(&mut self) -> u32 {
        0
    }

    fn next_u64(&mut self) -> u64 {
        0
    }

    fn fill_bytes(&mut self, dest: &mut [u8]) {
        for (to, from) in dest.iter_mut().zip(self.0) {
            *to = from;
        }
    }

    fn try_fill_bytes(&mut self, dest: &mut [u8]) -> Result<(), rand_core::Error> {
        self.fill_bytes(dest);
        Ok(())
    }
}

impl rand_core::CryptoRng for Fixed {}
pub(crate) const UNPAIRED: &str =
    "this device is not paired with forge; run `yi host pair` with a fresh code from the host";

fn fixture() -> Result<Value, serde_json::Error> {
    serde_json::from_str(FIXTURE)
}

fn text<'a>(doc: &'a Value, at: &str) -> Result<&'a str, String> {
    let found = doc.pointer(at).and_then(Value::as_str);
    found.ok_or_else(|| format!("the fixture has no text at {at}"))
}

fn unhex(hex: &str) -> Result<Vec<u8>, Box<dyn Error>> {
    let pairs = hex.as_bytes().chunks(2);
    let bytes = pairs.map(|pair| Ok(u8::from_str_radix(std::str::from_utf8(pair)?, 16)?));
    bytes.collect()
}

fn key(doc: &Value, at: &str) -> Result<[u8; 32], Box<dyn Error>> {
    Ok(NoiseKey::parse(text(doc, at)?)?.0)
}

fn client(doc: &Value) -> Result<Keys, Box<dyn Error>> {
    let secret = [key(doc, "/client/private")?, key(doc, "/client/public")?].concat();
    Ok(Keys::from_secret(&secret).ok_or("not a key pair")?)
}

/// Every frame `from` one side put on the wire in `phase`, each behind its length.
fn framed(doc: &Value, phase: &str, from: &str) -> Result<Vec<u8>, Box<dyn Error>> {
    let frames = doc.pointer(&format!("/{phase}/frames"));
    let frames = frames.and_then(Value::as_array).ok_or("no frames")?;
    let mut wire = Vec::new();
    for frame in frames.iter().filter(|frame| frame["from"] == from) {
        let body = unhex(frame["hex"].as_str().ok_or("no hex")?)?;
        wire.extend_from_slice(&u16::try_from(body.len())?.to_be_bytes());
        wire.extend_from_slice(&body);
    }
    Ok(wire)
}

/// The recorded host: its frames to read, and what this client wrote.
struct Played {
    host: Cursor<Vec<u8>>,
    wrote: Vec<u8>,
}

impl Read for Played {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.host.read(buf)
    }
}

impl Write for Played {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.wrote.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn played(doc: &Value, phase: &str) -> Result<Played, Box<dyn Error>> {
    Ok(Played {
        host: Cursor::new(framed(doc, phase, "host")?),
        wrote: Vec::new(),
    })
}

fn spake_random(doc: &Value) -> Result<[u8; 64], Box<dyn Error>> {
    let random = unhex(text(doc, "/pairing/clientSpakeRandom")?)?;
    Ok(<[u8; 64]>::try_from(random).map_err(|_| "not 64 bytes")?)
}

#[test]
fn the_code_gives_the_fixtures_relay_id_and_the_exchange_its_key() -> Check {
    let doc = fixture()?;
    let code = PairingCode::parse(text(&doc, "/code")?)?;
    assert_eq!(code.to_string(), "7K4M-2P9Q", "as the host shows it");
    assert_eq!(relay_id(&code)?, text(&doc, "/pairing/rendezvous")?);
    let other = PairingCode::parse("7K4M-0000")?;
    assert_eq!(
        relay_id(&other)?,
        relay_id(&code)?,
        "the tag alone names the id"
    );

    let frames = doc["pairing"]["frames"].as_array().ok_or("no frames")?;
    let sent = |at: usize| unhex(frames.get(at).and_then(|f| f["hex"].as_str()).unwrap_or(""));
    let (state, mine) = spake_start(&code, Some(&spake_random(&doc)?));
    assert_eq!(mine, sent(2)?, "the joiner's exchange frame");
    let psk = spake_end(state, &sent(3)?)?;
    assert_eq!(NoiseKey(*psk).hex(), text(&doc, "/pairing/psk")?);
    let host = NoiseKey(key(&doc, "/host/public")?);
    assert_eq!(
        wire::host_rendezvous(&host),
        text(&doc, "/host/rendezvous")?
    );
    Ok(())
}

#[test]
fn the_recorded_pairing_opens_and_is_written_again_byte_for_byte() -> Check {
    let doc = fixture()?;
    let code = PairingCode::parse(text(&doc, "/code")?)?;
    let me: PairHello = serde_json::from_value(doc["client"]["hello"].clone())?;
    let ephemeral = key(&doc, "/pairing/clientEphemeral")?;
    let random = spake_random(&doc)?;
    let mut host = played(&doc, "pairing")?;
    let fixed = (Some(&ephemeral), Some(&random));
    // The recording ends on the host's last word, empty: the host pinned the joiner.
    let (them, pinned, kept) = pair_over(&mut host, &client(&doc)?, &code, &me, fixed)?;
    assert_eq!(kept, Kept::Said, "the host's verdict was read");
    assert_eq!(
        NoiseKey(pinned.0).hex(),
        text(&doc, "/host/public")?,
        "the key pinned is the host's"
    );
    assert_eq!(serde_json::to_value(&them)?, doc["host"]["hello"]);
    assert_eq!(host.wrote, framed(&doc, "pairing", "client")?);
    Ok(())
}

/// Dies when a square code's link meets the host anywhere but under the hash of its whole
/// secret, or keys the exchange with less than all of it: the v5 recording replays here.
#[test]
fn a_square_codes_link_replays_its_recorded_pairing_byte_for_byte() -> Check {
    let doc: Value = serde_json::from_str(SQUARE)?;
    let link = yi_types::pairing::PairLink::parse(text(&doc, "/link")?)?;
    assert_eq!(relay_id(&link.code)?, text(&doc, "/pairing/rendezvous")?);
    let me: PairHello = serde_json::from_value(doc["client"]["hello"].clone())?;
    let (ephemeral, random) = (key(&doc, "/pairing/clientEphemeral")?, spake_random(&doc)?);
    let mut host = played(&doc, "pairing")?;
    let fixed = (Some(&ephemeral), Some(&random));
    let (them, pinned, _) = pair_over(&mut host, &client(&doc)?, &link.code, &me, fixed)?;
    assert_eq!(NoiseKey(pinned.0).hex(), text(&doc, "/host/public")?);
    assert_eq!(serde_json::to_value(&them)?, doc["host"]["hello"]);
    assert_eq!(host.wrote, framed(&doc, "pairing", "client")?);
    Ok(())
}

/// A pairing host written with the SPAKE2 and Noise libraries and none of this crate's code:
/// the whole exchange for `code`, then `last` sealed as its last word, or none and it hangs up.
fn pairing_host(
    stream: impl Read + Write + Send + 'static,
    private: [u8; 32],
    code: &'static str,
    last: Option<&'static str>,
) -> Hosted {
    named_host(stream, private, code.to_owned(), HOST_HELLO, last)
}

/// [`pairing_host`] whose hello is `hello`.
fn named_host(
    mut stream: impl Read + Write + Send + 'static,
    private: [u8; 32],
    code: String,
    hello: &'static str,
    last: Option<&'static str>,
) -> Hosted {
    std::thread::spawn(move || {
        frame_in(&mut stream)?;
        frame_out(&mut stream, &[wire::VERDICT_GO])?;
        let theirs = frame_in(&mut stream)?;
        let ids = (
            Identity::new(wire::SPAKE2_ID_JOINER),
            Identity::new(wire::SPAKE2_ID_HOST),
        );
        let (state, mine) = Spake2::<Ed25519Group>::start_b(&Password::new(&code), &ids.0, &ids.1);
        frame_out(&mut stream, &mine)?;
        let agreed = state.finish(&theirs).map_err(|error| error.to_string())?;
        let mut psk = [0u8; 32];
        Hkdf::<Sha256>::new(Some(wire::HKDF_SALT), &agreed)
            .expand(wire::HKDF_INFO_PSK, &mut psk)
            .map_err(|error| error.to_string())?;
        let mut noise = Builder::new(wire::NOISE_PAIR.parse()?)
            .local_private_key(&private)
            .psk(wire::PSK_POSITION, &psk)
            .prologue(wire::PAIR_PROLOGUE)
            .build_responder()?;
        let mut buf = vec![0u8; wire::FRAME_MAX];
        if noise
            .read_message(&frame_in(&mut stream)?, &mut buf)
            .is_err()
        {
            let said = b"the code did not match; 2 tries left";
            frame_out(
                &mut stream,
                &[[wire::VERDICT_REFUSED].as_slice(), said].concat(),
            )?;
            return Ok(Vec::new());
        }
        let len = noise.write_message(&[], &mut buf)?;
        frame_out(&mut stream, buf.get(..len).unwrap_or_default())?;
        noise.read_message(&frame_in(&mut stream)?, &mut buf)?;
        let mut sealed = noise.into_transport_mode()?;
        let len = sealed.write_message(hello.as_bytes(), &mut buf)?;
        frame_out(&mut stream, buf.get(..len).unwrap_or_default())?;
        let mut hello = vec![0u8; wire::FRAME_MAX];
        sealed.read_message(&frame_in(&mut stream)?, &mut hello)?;
        if let Some(last) = last {
            let len = sealed.write_message(last.as_bytes(), &mut buf)?;
            frame_out(&mut stream, buf.get(..len).unwrap_or_default())?;
        }
        Ok(Vec::new())
    })
}

/// A relay's two ends of one connection: the join line is read through the same buffer the
/// frames after it are.
struct Joined(BufReader<TcpStream>, TcpStream);

impl Read for Joined {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.0.read(buf)
    }
}

impl Write for Joined {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.1.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.1.flush()
    }
}

/// A relay and a host that pairs for `code` and hangs up with no last word, as one that could
/// not write its list does; a connect is then refused with `then`, or finds no host waiting.
fn forgetful(
    code: &'static str,
    private: [u8; 32],
    then: Option<&'static str>,
) -> Result<String, Box<dyn Error>> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let at = listener.local_addr()?.to_string();
    std::thread::spawn(move || {
        let sent = |error: Box<dyn Error + Send + Sync>| io::Error::other(error.to_string());
        for stream in listener.incoming().map_while(Result::ok) {
            let mut joined = Joined(BufReader::new(stream.try_clone()?), stream);
            let mut line = String::new();
            joined.0.read_line(&mut line)?;
            match (line.contains(" pair "), then) {
                (true, _) => {
                    joined.write_all(b"ok\n")?;
                    let _ended = pairing_host(joined, private, code, None).join();
                }
                (false, Some(why)) => {
                    joined.write_all(b"ok\n")?;
                    frame_in(&mut joined)?;
                    let refusal = [[wire::VERDICT_REFUSED].as_slice(), why.as_bytes()].concat();
                    frame_out(&mut joined, &refusal).map_err(sent)?;
                }
                (false, None) => {
                    joined.write_all(b"refused no host is waiting under this id\n")?;
                }
            }
        }
        Ok::<_, io::Error>(())
    });
    Ok(at)
}

#[test]
fn a_host_that_hung_up_unproved_is_not_taken_as_paired() -> Check {
    let (keys, host) = (Keys::make()?, Keys::make()?);
    let me: PairHello = serde_json::from_value(fixture()?["client"]["hello"].clone())?;
    let code = PairingCode::parse("7K4M2P9Q")?;
    let relay = forgetful("7K4M2P9Q", *host.private, Some(UNPAIRED))?;
    let kept = pair(&relay, &code, &keys, &me);
    assert_eq!(
        kept.err().as_deref(),
        Some("the host did not keep this pairing; get a new code on the host")
    );
    // Out of reach right after pairing, nothing proves it: a saved host could be one that kept
    // nothing, so the phone saves none and asks for a new code.
    let relay = forgetful("7K4M2P9Q", *host.private, None)?;
    let unproved = pair(&relay, &code, &keys, &me);
    assert_eq!(
        unproved.err().as_deref(),
        Some("Couldn't confirm the pairing with forge; pair again with a new code")
    );
    Ok(())
}

/// This client pairing with a played host that holds `theirs` for a code and ends with `last`.
fn paired(
    typed: &str,
    theirs: &'static str,
    last: Option<&'static str>,
) -> Result<Result<(PairHello, NoiseKey), Stop>, Box<dyn Error>> {
    let (keys, host) = (Keys::make()?, Keys::make()?);
    let (mut ours, far) = UnixStream::pair()?;
    let hosted = pairing_host(far, *host.private, theirs, last);
    let me: PairHello = serde_json::from_value(fixture()?["client"]["hello"].clone())?;
    let code = PairingCode::parse(typed)?;
    let done = pair_over(&mut ours, &keys, &code, &me, (None, None));
    let ended = hosted.join().map_err(|_| "the host panicked")?;
    ended.map_err(|error| error.to_string())?;
    Ok(done.map(|(them, pinned, _)| {
        assert_eq!(pinned, host.public, "the key pinned is the host's");
        (them, pinned)
    }))
}

#[test]
fn a_pairing_ends_on_the_hosts_last_word_empty_for_paired_or_else_why_not() -> Check {
    let code = "7K4M2P9Q";
    let (them, _) = paired("7k4m-2p9q", code, Some(""))?.map_err(Stop::said)?;
    assert_eq!(them.name, "forge");
    let full = "this host keeps no more than 8 paired devices; unpair one first";
    let refused = paired(code, code, Some(full))?.err();
    assert_eq!(refused, Some(Stop::Refused(full.to_owned())));
    // A host from before the last word hangs up after the hellos: that is paired too.
    let (them, _) = paired(code, code, None)?.map_err(Stop::said)?;
    assert_eq!(them.name, "forge");
    Ok(())
}

#[test]
fn a_wrong_secret_under_the_right_tag_is_refused_in_the_hosts_words() -> Check {
    let refused = paired("7K4M-0000", "7K4M2P9Q", Some(""))?.err();
    let said = "the code did not match; 2 tries left";
    assert_eq!(refused, Some(Stop::Refused(said.to_owned())));
    Ok(())
}

#[test]
fn a_refusal_where_the_hosts_exchange_frame_was_due_is_shown_as_sent() -> Check {
    let spent =
        "this code was spent by wrong attempts; run `yi daemon pair` on the host for a new one";
    let refusal = [[wire::VERDICT_REFUSED].as_slice(), spent.as_bytes()].concat();
    let mut wire_bytes = vec![0u8, 1, wire::VERDICT_GO];
    wire_bytes.extend_from_slice(&u16::try_from(refusal.len())?.to_be_bytes());
    wire_bytes.extend_from_slice(&refusal);
    let mut host = Played {
        host: Cursor::new(wire_bytes),
        wrote: Vec::new(),
    };
    let me: PairHello = serde_json::from_value(fixture()?["client"]["hello"].clone())?;
    let code = PairingCode::parse("7K4M2P9Q")?;
    let refused = pair_over(&mut host, &Keys::make()?, &code, &me, (None, None)).err();
    assert_eq!(refused, Some(Stop::Refused(spent.to_owned())));
    Ok(())
}

#[test]
fn the_recorded_connect_opens_and_is_written_again_byte_for_byte() -> Check {
    let doc = fixture()?;
    let ephemeral = key(&doc, "/connect/clientEphemeral")?;
    let host_key = NoiseKey(key(&doc, "/host/public")?);
    let mut host = played(&doc, "connect")?;
    let noise = connect_over(&mut host, &client(&doc)?, &host_key, Some(&ephemeral))?;
    let Played { host, mut wrote } = host;
    let (mut read, mut write) = halves(host, &mut wrote, noise);
    write.write_all(text(&doc, "/connect/request")?.as_bytes())?;
    let mut reply = String::new();
    read.read_to_string(&mut reply)?;
    assert_eq!(reply, text(&doc, "/connect/reply")?);
    drop(write);
    assert_eq!(wrote, framed(&doc, "connect", "client")?);
    Ok(())
}

/// What the played host does once the connect exchange is done.
enum Then {
    /// Sends back what each frame held, and reports each frame's length.
    Echo,
    /// Is cut by the relay, which says why.
    Cut(&'static str),
    /// Sends back what the first frame held, sealed once and written twice.
    Twice,
}

fn frame_in(from: &mut impl Read) -> io::Result<Vec<u8>> {
    let mut len = [0u8; 2];
    from.read_exact(&mut len)?;
    let mut body = vec![0u8; usize::from(u16::from_be_bytes(len))];
    from.read_exact(&mut body)?;
    Ok(body)
}

fn frame_out(to: &mut impl Write, body: &[u8]) -> Result<(), Box<dyn Error + Send + Sync>> {
    to.write_all(&u16::try_from(body.len())?.to_be_bytes())?;
    Ok(to.write_all(body)?)
}

/// A host written with the Noise library and none of this crate's framing: it admits the key
/// that opens, runs the connect exchange as the responder, then does `then`.
fn host(
    mut stream: UnixStream,
    private: [u8; 32],
    then: Then,
) -> JoinHandle<Result<Vec<usize>, Box<dyn Error + Send + Sync>>> {
    std::thread::spawn(move || {
        let opening = frame_in(&mut stream)?;
        let (_, client) = opening.split_first().ok_or("no opening frame")?;
        frame_out(&mut stream, &[wire::VERDICT_GO])?;
        let prologue = [wire::CONNECT_PROLOGUE, client].concat();
        let mut state = Builder::new(wire::NOISE_CONNECT.parse()?)
            .local_private_key(&private)
            .remote_public_key(client)
            .prologue(&prologue)
            .build_responder()?;
        let mut buf = vec![0u8; wire::FRAME_MAX];
        state.read_message(&frame_in(&mut stream)?, &mut buf)?;
        let len = state.write_message(&[], &mut buf)?;
        frame_out(&mut stream, buf.get(..len).unwrap_or_default())?;
        let mut noise = state.into_transport_mode()?;
        let mut lengths = Vec::new();
        if let Then::Cut(why) = then {
            stream.write_all(&wire::RELAY_FRAME_MARK)?;
            frame_out(&mut stream, why.as_bytes())?;
            return Ok(lengths);
        }
        let mut sealed = vec![0u8; wire::FRAME_MAX];
        while let Ok(frame) = frame_in(&mut stream) {
            lengths.push(frame.len());
            let len = noise.read_message(&frame, &mut buf)?;
            let plain = buf.get(..len).unwrap_or_default();
            let len = noise.write_message(plain, &mut sealed)?;
            frame_out(&mut stream, sealed.get(..len).unwrap_or_default())?;
            if matches!(then, Then::Twice) {
                frame_out(&mut stream, sealed.get(..len).unwrap_or_default())?;
            }
        }
        Ok(lengths)
    })
}

type Halves = (Opener<UnixStream>, Sealer<UnixStream>);
type Hosted = JoinHandle<Result<Vec<usize>, Box<dyn Error + Send + Sync>>>;

/// This client connected to a played host over a socket pair.
fn connected(then: Then) -> Result<(Halves, UnixStream, Hosted), Box<dyn Error>> {
    let (keys, theirs) = (Keys::make()?, Keys::make()?);
    let (mut ours, far) = UnixStream::pair()?;
    let hosted = host(far, *theirs.private, then);
    let noise = connect_over(&mut ours, &keys, &theirs.public, None)?;
    let shut = ours.try_clone()?;
    Ok((halves(ours.try_clone()?, ours, noise), shut, hosted))
}

#[test]
fn later_messages_open_and_a_payload_is_cut_at_the_piece_limit() -> Check {
    let ((mut read, mut write), shut, hosted) = connected(Then::Echo)?;
    // At the limit, one past it, several pieces, and one byte: eight messages each way.
    let sizes = [PIECE, PIECE + 1, 3 * PIECE + 7, 1];
    let payloads = sizes.map(|size| {
        let bytes = (0..size).map(|at| u8::try_from(at % 251).unwrap_or(0));
        bytes.collect::<Vec<u8>>()
    });
    let total: usize = sizes.iter().sum();
    // The echo fills the socket while this side still writes, so it is read on a thread.
    let reader = std::thread::spawn(move || {
        let mut back = vec![0u8; total];
        read.read_exact(&mut back).map(|()| back)
    });
    for payload in &payloads {
        write.write_all(payload)?;
    }
    let back = reader.join().map_err(|_| "the reader panicked")??;
    assert!(back == payloads.concat(), "the echo is what was sent");
    shut.shutdown(Shutdown::Both)?;
    let lengths = hosted.join().map_err(|_| "the host panicked")?;
    let (full, tag) = (wire::FRAME_MAX, wire::TAG_LEN);
    assert_eq!(
        lengths.map_err(|error| error.to_string())?,
        [full, full, 1 + tag, full, full, full, 7 + tag, 1 + tag]
    );
    Ok(())
}

#[test]
fn the_relays_notice_is_its_reason_not_a_frame_that_fails_to_open() -> Check {
    let why = "no bytes either way for 900 s (limit idle 900 s)";
    let ((mut read, _write), _shut, hosted) = connected(Then::Cut(why))?;
    let said = read.read(&mut [0u8; 16]).err().ok_or("it read a frame")?;
    assert_eq!(
        said.to_string(),
        format!("the relay cut the connection: {why}")
    );
    hosted
        .join()
        .map_err(|_| "the host panicked")?
        .map_err(|error| error.to_string())?;

    // The same notice where a verdict was due, while pairing.
    let mut early = Cursor::new([[0u8, 0, 0, 4].as_slice(), b"idle"].concat());
    assert_eq!(
        verdict(&mut early),
        Err(Stop::Lost("the relay cut the connection: idle".to_owned()))
    );
    Ok(())
}

/// What the host behind the played relay does with whoever joins.
#[derive(Clone, Copy)]
enum Meets {
    /// Refuses the opening frame, in these words.
    Refuses(&'static str),
    /// Says go, then answers the exchange with bytes that are no Noise message.
    Garbles,
}

/// A relay with one host waiting under `id`, and how many joins it has taken.
fn relay(id: String, meets: Meets) -> Result<(String, Arc<AtomicUsize>), Box<dyn Error>> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let at = listener.local_addr()?.to_string();
    let joins = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&joins);
    std::thread::spawn(move || {
        let sent = |error: Box<dyn Error + Send + Sync>| io::Error::other(error.to_string());
        for mut stream in listener.incoming().map_while(Result::ok) {
            counted.fetch_add(1, Ordering::SeqCst);
            let mut line = String::new();
            let mut reader = BufReader::new(stream.try_clone()?);
            reader.read_line(&mut line)?;
            if line.trim_end().rsplit(' ').next() != Some(id.as_str()) {
                stream.write_all(b"refused no host is waiting under this id\n")?;
                continue;
            }
            stream.write_all(b"ok\n")?;
            frame_in(&mut reader)?;
            match meets {
                Meets::Refuses(why) => {
                    let refusal = [[wire::VERDICT_REFUSED].as_slice(), why.as_bytes()].concat();
                    frame_out(&mut stream, &refusal).map_err(sent)?;
                }
                Meets::Garbles => {
                    frame_out(&mut stream, &[wire::VERDICT_GO]).map_err(sent)?;
                    frame_in(&mut reader)?;
                    frame_out(&mut stream, &[7u8; 48]).map_err(sent)?;
                }
            }
        }
        Ok::<_, io::Error>(())
    });
    Ok((at, joins))
}

/// A relay whose host pairs for `code`, says `hello`, and pins whoever joins.
pub(crate) fn welcoming(code: String, hello: &'static str) -> Result<String, Box<dyn Error>> {
    let private = *Keys::make()?.private;
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let at = listener.local_addr()?.to_string();
    std::thread::spawn(move || {
        for stream in listener.incoming().map_while(Result::ok) {
            let mut joined = Joined(BufReader::new(stream.try_clone()?), stream);
            joined.0.read_line(&mut String::new())?;
            joined.write_all(b"ok\n")?;
            let _ended = named_host(joined, private, code.clone(), hello, Some("")).join();
        }
        Ok::<_, io::Error>(())
    });
    Ok(at)
}

/// A held relay's address, the sender that lets its host go, and where it says it is done.
pub(crate) type Holding = (String, Sender<()>, Receiver<()>);

/// [`welcoming`] for one join, held until `go` is sent; `ended` is sent once the host is done.
pub(crate) fn holding(code: String, hello: &'static str) -> Result<Holding, Box<dyn Error>> {
    let private = *Keys::make()?.private;
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let at = listener.local_addr()?.to_string();
    let ((go, gate), (done, ended)) = (std::sync::mpsc::channel(), std::sync::mpsc::channel());
    std::thread::spawn(move || {
        let (stream, _) = listener.accept()?;
        let mut joined = Joined(BufReader::new(stream.try_clone()?), stream);
        joined.0.read_line(&mut String::new())?;
        gate.recv().map_err(io::Error::other)?;
        joined.write_all(b"ok\n")?;
        let _ended = named_host(joined, private, code, hello, Some("")).join();
        done.send(()).map_err(io::Error::other)
    });
    Ok((at, go, ended))
}

/// A relay with one host waiting under `id`, which refuses whoever joins with `why`.
pub(crate) fn refusing(id: String, why: &'static str) -> Result<String, Box<dyn Error>> {
    Ok(relay(id, Meets::Refuses(why))?.0)
}

fn linked(relay: &str, host: &Keys, keys: &Keys) -> NoiseLink {
    let source = keys.clone();
    let source: KeySource = Arc::new(move || Ok(source.clone()));
    NoiseLink::new(relay.to_owned(), "forge".to_owned(), host.public, source)
}

#[test]
fn a_host_that_refused_is_not_dialed_again_until_its_row_is_pressed() -> Check {
    let (host, keys) = (Keys::make()?, Keys::make()?);
    let (at, joins) = relay(
        wire::host_rendezvous(&host.public),
        Meets::Refuses(UNPAIRED),
    )?;
    let mut link = linked(&at, &host, &keys);
    for attempt in 1..=3 {
        let refused = link.open().err().ok_or("an unpaired key was let in")?;
        assert_eq!(
            refused,
            Down::Closed(UNPAIRED.to_owned()),
            "attempt {attempt}"
        );
    }
    assert_eq!(
        joins.load(Ordering::SeqCst),
        1,
        "one dial: the refusal stands"
    );
    // Pressing the host's row makes a new link, which asks the host again.
    assert!(linked(&at, &host, &keys).open().is_err());
    assert_eq!(joins.load(Ordering::SeqCst), 2);

    // A relay with no such host waiting may have one a moment later: that is asked each time.
    let mut early = linked(&at, &Keys::make()?, &keys);
    assert!(early.open().is_err() && early.open().is_err());
    assert_eq!(
        joins.load(Ordering::SeqCst),
        4,
        "no host waiting is tried again"
    );
    Ok(())
}

#[test]
fn a_failed_connect_exchange_stands_as_a_refusal_does() -> Check {
    let (host, keys) = (Keys::make()?, Keys::make()?);
    let (at, joins) = relay(wire::host_rendezvous(&host.public), Meets::Garbles)?;
    let mut link = linked(&at, &host, &keys);
    let failed = "the host's key changed, or the connection was damaged";
    for _ in 0..3 {
        assert_eq!(link.open().err(), Some(Down::Closed(failed.to_owned())));
    }
    assert_eq!(
        joins.load(Ordering::SeqCst),
        1,
        "a key that fails once fails each time"
    );
    Ok(())
}

#[test]
fn a_frame_cut_short_is_said_to_be_cut_and_is_not_a_clean_close() -> Check {
    // A sealed frame that promises 40 bytes and brings 3, then the end.
    let (keys, theirs) = (Keys::make()?, Keys::make()?);
    let (mut ours, far) = UnixStream::pair()?;
    let hosted = host(far, *theirs.private, Then::Echo);
    let noise = connect_over(&mut ours, &keys, &theirs.public, None)?;
    hosted_ends(&ours, hosted)?;
    let cut = Cursor::new(vec![0u8, 40, 1, 2, 3]);
    let (mut read, _write) = halves(cut, Vec::new(), noise);
    let said = read
        .read(&mut [0u8; 16])
        .err()
        .ok_or("a cut frame read as a clean end")?;
    assert_eq!(said.to_string(), "the connection was cut inside a frame");

    // One byte of a length, then the end.
    let mut half = Cursor::new(vec![0u8]);
    assert_eq!(
        verdict(&mut half).err().map(Stop::said),
        Some("the connection was cut inside a frame".to_owned())
    );
    // The relay's notice, cut before its reason was whole.
    let mut notice = Cursor::new(vec![0u8, 0, 0, 9, b'i', b'd']);
    assert_eq!(
        verdict(&mut notice).err().map(Stop::said),
        Some("the relay cut the connection: its reason was cut short".to_owned())
    );
    // No byte at all is the other side gone, which is not a cut frame.
    let mut gone = Cursor::new(Vec::new());
    assert_eq!(
        verdict(&mut gone).err().map(Stop::said),
        Some("the host closed the connection".to_owned())
    );
    Ok(())
}

fn hosted_ends(ours: &UnixStream, hosted: Hosted) -> Check {
    ours.shutdown(Shutdown::Both)?;
    let ended = hosted.join().map_err(|_| "the host panicked")?;
    ended.map_err(|error| error.to_string())?;
    Ok(())
}

#[test]
fn a_recorded_connect_played_again_opens_nothing() -> Check {
    // The fixture's host frames against a client that draws its own ephemeral key, as a
    // relay replaying an old connection would send them.
    let doc = fixture()?;
    let host_key = NoiseKey(key(&doc, "/host/public")?);
    let mut replayed = played(&doc, "connect")?;
    let refused = connect_over(&mut replayed, &client(&doc)?, &host_key, None).err();
    assert_eq!(
        refused.map(Stop::said),
        Some("the host's key changed, or the connection was damaged".to_owned())
    );

    // Inside a live connection, a sealed frame sent twice opens once.
    let ((mut read, mut write), _shut, hosted) = connected(Then::Twice)?;
    write.write_all(b"ping")?;
    let mut once = [0u8; 4];
    read.read_exact(&mut once)?;
    assert_eq!(&once, b"ping");
    let again = read
        .read(&mut once)
        .err()
        .ok_or("a replayed frame opened")?;
    assert_eq!(again.to_string(), "a frame from the host did not open");
    drop(hosted);
    Ok(())
}

#[test]
fn a_refusal_is_shown_in_the_words_of_whoever_refused() -> Check {
    let host = Keys::make()?;
    let relay = refusing(wire::host_rendezvous(&host.public), UNPAIRED)?;
    let keys = Keys::make()?;
    let mut link = linked(&relay, &host, &keys);
    assert_eq!(link.far().as_deref(), Some("forge"), "a paired host is far");
    let refused = link.open().err().ok_or("an unpaired key was let in")?;
    assert_eq!(refused, Down::Closed(UNPAIRED.to_owned()));

    // A code no host waits under: the relay's own refusal, since only it can tell.
    let me: PairHello = serde_json::from_value(fixture()?["client"]["hello"].clone())?;
    let wrong = PairingCode::parse("0000-0000")?;
    let refused = pair(&relay, &wrong, &keys, &me).err().ok_or("it paired")?;
    assert_eq!(
        refused,
        format!("the relay at {relay} refused: no host is waiting under this id")
    );
    Ok(())
}

#[test]
fn words_from_the_wire_lose_what_would_turn_or_clear_the_screen() {
    let said = "re\u{202e}fused\u{7}: \u{e9}t\u{e9} \u{2066}x\u{2069}\n";
    assert_eq!(words(said.as_bytes(), 400), "refused: \u{e9}t\u{e9} x");
    assert_eq!(
        words("h\u{e9}llo".as_bytes(), 2),
        "h\u{e9}…",
        "cut by character"
    );
    assert_eq!(
        words(&[0xff, b'a'], 400),
        "\u{fffd}a",
        "bytes that are no text"
    );
    assert_eq!(words(b"", 400), "");
    // Each mark that hides ink or turns a line, alone between two letters.
    for mark in "\u{61c}\u{200b}\u{200e}\u{200f}\u{2028}\u{2029}\u{2060}\u{feff}".chars() {
        let said = format!("a{mark}b");
        assert_eq!(
            words(said.as_bytes(), 400),
            "ab",
            "U+{:04X}",
            u32::from(mark)
        );
    }
}

/// Dies when a Mac whose name gives an address nobody listens on first cannot be paired.
#[test]
fn a_relay_is_reached_at_whichever_of_its_addresses_answers() -> Check {
    let shut = TcpListener::bind("127.0.0.1:0")?.local_addr()?;
    let relay = TcpListener::bind("127.0.0.1:0")?;
    let open = relay.local_addr()?;
    let tcp = reach(&[shut, open], Duration::ZERO, |at| {
        TcpStream::connect_timeout(at, DIAL)
    })?;
    assert_eq!(tcp.peer_addr()?, open);
    Ok(())
}

/// Dies when a first pairing fails while iOS still asks about the local network, when its failure
/// does not say what to check, or when any other connect waits or says so too.
#[test]
fn only_a_first_pairing_waits_for_the_local_network_answer_and_says_what_to_check() -> Check {
    let tries = AtomicUsize::new(0);
    let opened = |purpose: &str, yes: usize, held: ErrorKind| {
        tries.store(0, Ordering::Relaxed);
        open("192.0.2.9:7421", purpose, |_| {
            // What iOS answers a connect with until the person allows it, its error 65.
            match tries.fetch_add(1, Ordering::Relaxed) {
                n if n >= yes => Ok(()),
                _ => Err(io::Error::from(held)),
            }
        })
    };
    let (pair, connect) = (wire::JOIN_PURPOSE_PAIR, wire::JOIN_PURPOSE_CONNECT);
    let (held, never) = (ErrorKind::HostUnreachable, usize::MAX);
    opened(pair, 2, held)?;
    let bare = |kind| {
        let error = io::Error::from(kind);
        format!("cannot reach the relay at 192.0.2.9:7421: {error}")
    };
    let no = format!(
        "{}; check that this phone is on the host's Wi-Fi and that Settings, Privacy & Security, Local Network lets Yi in",
        bare(held)
    );
    assert_eq!(opened(pair, never, held), Err(no));
    assert_eq!(opened(connect, 2, held), Err(bare(held)));
    assert_eq!(tries.load(Ordering::Relaxed), 1, "a later connect waited");
    let off = ErrorKind::ConnectionRefused;
    assert_eq!(opened(pair, 2, off), Err(bare(off)));
    Ok(())
}
