use ring::rand::SecureRandom;
use std::io::{Read, Write};
use std::sync::Mutex;
use std::time::{Duration, SystemTime};

use miniz_oxide::inflate::stream::InflateState;
use miniz_oxide::{DataFormat, MZError, MZFlush, MZStatus};

use crate::request::{ProxyConfig, websocket_agent};

const GUID: &str = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";
const EXTENSIONS: &str = "permessage-deflate; client_max_window_bits";
const MAX_MESSAGE: usize = 64 * 1024 * 1024;

pub enum ConnectError {
    Rejected(u16, String),
    Failed(String),
}

pub struct Connection {
    stream: ureq::Upgrade,
    inflater: Option<Inflater>,
    opened: SystemTime,
}

/// Incident: live, 2026-12-28, the Codex backend closed a socket left idle between 60 and 120
/// seconds; it also ends every socket at 60 minutes.
const IDLE_LIMIT: Duration = Duration::from_secs(45);
const AGE_LIMIT: Duration = Duration::from_secs(50 * 60);

struct Idle {
    key: String,
    since: SystemTime,
    connection: Connection,
}

static IDLE: Mutex<Vec<Idle>> = Mutex::new(Vec::new());

/// Invariant: wall time, not a monotonic clock, which stops while a laptop sleeps.
#[expect(
    clippy::disallowed_methods,
    reason = "a held socket's age is measured against the server's own limits"
)]
pub(crate) fn clock() -> SystemTime {
    SystemTime::now()
}

pub(crate) fn within(since: SystemTime, limit: Duration) -> bool {
    since.elapsed().is_ok_and(|elapsed| elapsed < limit)
}

pub(crate) fn close_idle() {
    if let Ok(mut idle) = IDLE.lock() {
        idle.retain(|held| {
            within(held.since, IDLE_LIMIT) && within(held.connection.opened, AGE_LIMIT)
        });
    }
}

pub fn take_idle(key: &str) -> Option<Connection> {
    close_idle();
    let mut idle = IDLE.lock().ok()?;
    let at = idle.iter().position(|held| held.key == key)?;
    Some(idle.swap_remove(at).connection)
}

pub fn keep_idle(key: String, connection: Connection) {
    close_idle();
    if let Ok(mut idle) = IDLE.lock() {
        idle.push(Idle {
            key,
            since: clock(),
            connection,
        });
    }
}

struct Inflater {
    state: Box<InflateState>,
    reset_after: bool,
}

struct Frame {
    fin: bool,
    compressed: bool,
    opcode: u8,
    payload: Vec<u8>,
}

pub fn connect(
    url: &str,
    headers: &[(String, String)],
    proxy: Option<&ProxyConfig>,
    read_timeout: Duration,
) -> Result<Connection, ConnectError> {
    let key = websocket_key()?;
    let agent = websocket_agent(url, proxy, read_timeout);
    let mut request = agent
        .get(url)
        .set("Connection", "Upgrade")
        .set("Upgrade", "websocket")
        .set("Sec-WebSocket-Version", "13")
        .set("Sec-WebSocket-Key", &key);
    for (name, value) in headers {
        request = request.set(name, value);
    }
    request = request.set("sec-websocket-extensions", EXTENSIONS);
    let response = match request.call() {
        Ok(response) => response,
        Err(ureq::Error::Status(status, response)) => {
            return Err(ConnectError::Rejected(
                status,
                response.status_text().to_owned(),
            ));
        }
        Err(error) => return Err(ConnectError::Failed(error.to_string())),
    };
    if response.status() != 101 {
        return Err(ConnectError::Rejected(
            response.status(),
            response.status_text().to_owned(),
        ));
    }
    if let Some(accept) = response.header("sec-websocket-accept")
        && accept != websocket_accept(&key)
    {
        return Err(ConnectError::Failed(
            "WebSocket accept header does not match the key".to_owned(),
        ));
    }
    let extensions = response
        .header("sec-websocket-extensions")
        .unwrap_or_default()
        .to_ascii_lowercase();
    let inflater = extensions.contains("permessage-deflate").then(|| Inflater {
        state: InflateState::new_boxed(DataFormat::Raw),
        reset_after: extensions.contains("server_no_context_takeover"),
    });
    let Some(stream) = response.into_upgrade() else {
        return Err(ConnectError::Failed(
            "WebSocket response did not produce an upgraded stream".to_owned(),
        ));
    };
    stream
        .set_read_timeout(Some(read_timeout))
        .map_err(|error| ConnectError::Failed(format!("WebSocket read timeout: {error}")))?;
    Ok(Connection {
        stream,
        inflater,
        opened: clock(),
    })
}

impl Connection {
    pub fn send_text(&mut self, message: &str) -> Result<(), String> {
        self.send_frame(0x1, message.as_bytes())
    }

    pub fn recv_text(&mut self) -> Result<String, String> {
        let mut collecting = false;
        let mut compressed = false;
        let mut message = Vec::new();
        loop {
            let frame = self.read_frame()?;
            if frame.compressed && self.inflater.is_none() {
                return Err("WebSocket compressed frame without negotiation".to_owned());
            }
            match frame.opcode {
                0x0 => {
                    if !collecting {
                        return Err("WebSocket continuation without a message".to_owned());
                    }
                    if message.len().saturating_add(frame.payload.len()) > MAX_MESSAGE {
                        return Err("WebSocket message exceeds the size cap".to_owned());
                    }
                    message.extend_from_slice(&frame.payload);
                    if frame.fin {
                        break;
                    }
                }
                0x1 | 0x2 => {
                    if collecting {
                        return Err(
                            "WebSocket message started before prior message ended".to_owned()
                        );
                    }
                    collecting = true;
                    compressed = frame.compressed;
                    message = frame.payload;
                    if frame.fin {
                        break;
                    }
                }
                0x8 => return Err("WebSocket connection closed".to_owned()),
                0x9 => self.send_frame(0xA, &frame.payload)?,
                0xA => {}
                other => return Err(format!("WebSocket opcode {other} is not supported")),
            }
        }
        let bytes = if compressed {
            self.inflater
                .as_mut()
                .ok_or_else(|| "WebSocket compressed message without inflater".to_owned())?
                .inflate(&message)?
        } else {
            message
        };
        String::from_utf8(bytes).map_err(|error| format!("WebSocket UTF-8: {error}"))
    }

    fn send_frame(&mut self, opcode: u8, payload: &[u8]) -> Result<(), String> {
        let length = payload.len();
        let mut out = Vec::with_capacity(length.saturating_add(14));
        out.push(0x80 | opcode);
        if length <= 125 {
            out.push(0x80 | length as u8);
        } else if length <= u16::MAX as usize {
            out.push(0x80 | 126);
            out.extend((length as u16).to_be_bytes());
        } else {
            out.push(0x80 | 127);
            out.extend((length as u64).to_be_bytes());
        }
        let mask = random_bytes::<4>()?;
        out.extend_from_slice(&mask);
        for (index, byte) in payload.iter().enumerate() {
            out.push(byte ^ mask[index & 3]);
        }
        self.stream
            .write_all(&out)
            .and_then(|()| self.stream.flush())
            .map_err(|error| format!("WebSocket write: {error}"))
    }

    fn read_frame(&mut self) -> Result<Frame, String> {
        let head = self.read_exact::<2>()?;
        let fin = head[0] & 0x80 != 0;
        let compressed = head[0] & 0x40 != 0;
        let opcode = head[0] & 0x0F;
        let masked = head[1] & 0x80 != 0;
        let mut length = (head[1] & 0x7F) as usize;
        if length == 126 {
            length = u16::from_be_bytes(self.read_exact::<2>()?) as usize;
        } else if length == 127 {
            let wide = u64::from_be_bytes(self.read_exact::<8>()?);
            length = usize::try_from(wide).map_err(|_| "WebSocket frame length".to_owned())?;
        }
        if length > MAX_MESSAGE {
            return Err("WebSocket frame exceeds the size cap".to_owned());
        }
        let mask = masked.then(|| self.read_exact::<4>()).transpose()?;
        let mut payload = vec![0u8; length];
        self.stream
            .read_exact(&mut payload)
            .map_err(|error| format!("WebSocket read: {error}"))?;
        if let Some(mask) = mask {
            for (index, byte) in payload.iter_mut().enumerate() {
                *byte ^= mask[index & 3];
            }
        }
        Ok(Frame {
            fin,
            compressed,
            opcode,
            payload,
        })
    }

    fn read_exact<const N: usize>(&mut self) -> Result<[u8; N], String> {
        let mut bytes = [0u8; N];
        self.stream
            .read_exact(&mut bytes)
            .map_err(|error| format!("WebSocket read: {error}"))?;
        Ok(bytes)
    }
}

impl Inflater {
    fn inflate(&mut self, payload: &[u8]) -> Result<Vec<u8>, String> {
        let mut input = payload.to_vec();
        if !input.ends_with(&[0x00, 0x00, 0xFF, 0xFF]) {
            input.extend_from_slice(&[0x00, 0x00, 0xFF, 0xFF]);
        }
        let mut output = Vec::new();
        let mut chunk = vec![0u8; 16_384];
        let mut position = 0usize;
        loop {
            let result = miniz_oxide::inflate::stream::inflate(
                &mut self.state,
                &input[position..],
                &mut chunk,
                MZFlush::Sync,
            );
            position = position.saturating_add(result.bytes_consumed);
            output.extend_from_slice(&chunk[..result.bytes_written]);
            match result.status {
                Ok(MZStatus::Ok) => {}
                Ok(MZStatus::StreamEnd) => break,
                Ok(MZStatus::NeedDict) => {
                    return Err("WebSocket inflate requires a dictionary".to_owned());
                }
                Err(MZError::Buf) => {
                    if position >= input.len() && result.bytes_written == 0 {
                        break;
                    }
                    if result.bytes_consumed == 0 && result.bytes_written == 0 {
                        return Err("WebSocket inflate stalled".to_owned());
                    }
                }
                Err(error) => return Err(format!("WebSocket inflate: {error:?}")),
            }
            if position >= input.len() && result.bytes_written == 0 {
                break;
            }
            if result.bytes_consumed == 0 && result.bytes_written == 0 {
                return Err("WebSocket inflate stalled".to_owned());
            }
        }
        if self.reset_after {
            self.state.reset(DataFormat::Raw);
        }
        Ok(output)
    }
}

fn websocket_key() -> Result<String, ConnectError> {
    let bytes = random_bytes::<16>().map_err(ConnectError::Failed)?;
    Ok(yi_types::encoding::base64(&bytes))
}

pub(crate) fn websocket_accept(key: &str) -> String {
    let input = format!("{key}{GUID}");
    let digest = ring::digest::digest(&ring::digest::SHA1_FOR_LEGACY_USE_ONLY, input.as_bytes());
    yi_types::encoding::base64(digest.as_ref())
}

fn random_bytes<const N: usize>() -> Result<[u8; N], String> {
    let rng = ring::rand::SystemRandom::new();
    let mut bytes = [0u8; N];
    rng.fill(&mut bytes)
        .map_err(|_| "system random source unavailable".to_owned())?;
    Ok(bytes)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::net::TcpListener;

    pub(crate) fn read_head(stream: &mut std::net::TcpStream) -> String {
        let mut data = Vec::new();
        let mut byte = [0u8; 1];
        while !data.ends_with(b"\r\n\r\n") {
            stream.read_exact(&mut byte).unwrap();
            data.push(byte[0]);
        }
        String::from_utf8(data).unwrap()
    }

    #[test]
    fn handshake_and_frame_roundtrip() -> Result<(), Box<dyn std::error::Error>> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let port = listener.local_addr()?.port();
        let server = crate::threads::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            let head = read_head(&mut socket);
            let key = head
                .lines()
                .find_map(|line| line.strip_prefix("Sec-WebSocket-Key: "))
                .unwrap()
                .trim()
                .to_owned();
            let accept = websocket_accept(&key);
            socket
                .write_all(
                    format!(
                        "HTTP/1.1 101 Switching Protocols\r\nConnection: Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Accept: {accept}\r\n\r\n"
                    )
                    .as_bytes(),
                )
                .unwrap();
            let mut header = [0u8; 2];
            socket.read_exact(&mut header).unwrap();
            let mask_len = header[1] & 0x7f;
            let mask = if header[1] & 0x80 != 0 {
                let mut mask = [0u8; 4];
                socket.read_exact(&mut mask).unwrap();
                mask
            } else {
                [0; 4]
            };
            let mut payload = vec![0u8; mask_len as usize];
            socket.read_exact(&mut payload).unwrap();
            for (index, byte) in payload.iter_mut().enumerate() {
                *byte ^= mask[index & 3];
            }
            let reply = br#"{"type":"response.completed"}"#;
            let mut frame = vec![0x81, reply.len() as u8];
            frame.extend_from_slice(reply);
            socket.write_all(&frame).unwrap();
            head
        });
        let mut connection = connect(
            &format!("http://127.0.0.1:{port}/backend-api/codex/responses"),
            &[
                ("originator".to_owned(), "codex_exec".to_owned()),
                (
                    "version".to_owned(),
                    yi_types::CODEX_CLIENT_VERSION.to_owned(),
                ),
            ],
            None,
            Duration::from_secs(5),
        )
        .map_err(|_| "connect failed")?;
        connection.send_text("hello")?;
        let reply = connection.recv_text()?;
        assert_eq!(reply, r#"{"type":"response.completed"}"#);
        let head = server.join().unwrap();
        let names: Vec<&str> = head
            .lines()
            .skip(1)
            .filter(|line| !line.is_empty())
            .filter_map(|line| line.split_once(':').map(|(name, _)| name))
            .collect();
        assert_eq!(
            names,
            [
                "Host",
                "Connection",
                "Upgrade",
                "Sec-WebSocket-Version",
                "Sec-WebSocket-Key",
                "originator",
                "version",
                "sec-websocket-extensions",
            ]
        );
        assert!(head.starts_with("GET /backend-api/codex/responses HTTP/1.1\r\n"));
        assert!(head.contains("originator: codex_exec\r\n"));
        assert!(head.contains(&format!("version: {}\r\n", yi_types::CODEX_CLIENT_VERSION)));
        assert!(
            head.contains(
                "sec-websocket-extensions: permessage-deflate; client_max_window_bits\r\n"
            )
        );
        assert!(!head.contains("accept:"));
        assert!(!head.contains("content-type:"));
        assert!(!head.contains("accept:"));
        assert!(!head.contains("content-type:"));
        Ok(())
    }
}

#[cfg(test)]
mod deflate_tests {
    use super::*;

    #[test]
    fn inflate_decodes_permessage_deflate_payload() -> Result<(), Box<dyn std::error::Error>> {
        let hex = "aa562aa92c4855b2522a4a2d2ec8cf2b4ed54bcecf2dc8492d494d51aa05000000ffff";
        let bytes = hex
            .as_bytes()
            .chunks_exact(2)
            .map(|pair| {
                let text = std::str::from_utf8(pair)?;
                Ok(u8::from_str_radix(text, 16)?)
            })
            .collect::<Result<Vec<_>, Box<dyn std::error::Error>>>()?;
        let mut inflater = Inflater {
            state: InflateState::new_boxed(DataFormat::Raw),
            reset_after: false,
        };
        assert_eq!(
            inflater.inflate(&bytes)?,
            br#"{"type":"response.completed"}"#
        );
        Ok(())
    }
}
