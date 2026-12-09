use std::io::{self, Read, Write};
use std::sync::{Arc, OnceLock};

use ureq::rustls::pki_types::ServerName;
use ureq::rustls::{ClientConfig, ClientConnection, StreamOwned};
use ureq::{ReadWrite, TlsConnector};

const ORDER: [&str; 5] = [
    "Host",
    "User-Agent",
    "Content-Length",
    "Authorization",
    "Content-Type",
];
const DROPPED: [&str; 2] = ["accept", "accept-encoding"];

pub fn mirrored(url: &str) -> bool {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    let host = rest.split(['/', ':']).next().unwrap_or_default();
    host.ends_with("cloudcode-pa.googleapis.com")
}

pub fn rewrite_prelude(prelude: &str) -> Option<String> {
    let mut lines = prelude.split("\r\n");
    let request_line = lines.next()?;
    let headers: Vec<(&str, &str)> = lines
        .take_while(|line| !line.is_empty())
        .filter_map(|line| line.split_once(':'))
        .map(|(name, value)| (name.trim(), value.trim()))
        .collect();
    let mut out = format!("{request_line}\r\n");
    for wanted in ORDER {
        if let Some((_, value)) = headers
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case(wanted))
        {
            out.push_str(&format!("{wanted}: {value}\r\n"));
        }
    }
    for (name, value) in &headers {
        let known = ORDER.iter().any(|held| held.eq_ignore_ascii_case(name));
        let dropped = DROPPED.iter().any(|held| held.eq_ignore_ascii_case(name));
        if !known && !dropped {
            out.push_str(&format!("{name}: {value}\r\n"));
        }
    }
    out.push_str("\r\n");
    Some(out)
}

fn header_value<'a>(prelude: &'a str, wanted: &str) -> Option<&'a str> {
    prelude
        .split("\r\n")
        .skip(1)
        .take_while(|line| !line.is_empty())
        .filter_map(|line| line.split_once(':'))
        .find(|(name, _)| name.trim().eq_ignore_ascii_case(wanted))
        .map(|(_, value)| value.trim())
}

pub struct Rewriter<W: Write> {
    inner: W,
    head: Vec<u8>,
    body_left: usize,
    bypass: bool,
}

impl<W: Write> Rewriter<W> {
    pub fn new(inner: W) -> Self {
        Self {
            inner,
            head: Vec::new(),
            body_left: 0,
            bypass: false,
        }
    }

    fn send_body(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let take = bytes.len().min(self.body_left);
        let (now, rest) = bytes.split_at(take);
        self.inner.write_all(now)?;
        self.body_left = self.body_left.saturating_sub(take);
        Ok(bytes.len().saturating_sub(rest.len()))
    }

    fn start_request(&mut self, end: usize) -> io::Result<()> {
        let (prelude, after) = self.head.split_at(end);
        let after = after.to_vec();
        let text = String::from_utf8_lossy(prelude).into_owned();
        self.head.clear();
        let length = header_value(&text, "content-length").and_then(|value| value.parse().ok());
        if header_value(&text, "transfer-encoding").is_some() {
            self.bypass = true;
        }
        let sent = rewrite_prelude(&text).unwrap_or(text);
        self.inner.write_all(sent.as_bytes())?;
        self.body_left = length.unwrap_or(0);
        let used = self.send_body(&after)?;
        if let Some(rest) = after.get(used..) {
            self.head.extend_from_slice(rest);
        }
        Ok(())
    }
}

impl<W: Write> Write for Rewriter<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if self.bypass {
            return self.inner.write(buf);
        }
        let used = self.send_body(buf)?;
        if let Some(rest) = buf.get(used..) {
            self.head.extend_from_slice(rest);
        }
        while let Some(at) = self
            .head
            .windows(4)
            .position(|window| window == b"\r\n\r\n")
        {
            self.start_request(at.saturating_add(4))?;
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

type Tls = StreamOwned<ClientConnection, Box<dyn ReadWrite>>;

struct MirrorStream(Rewriter<Tls>);

impl std::fmt::Debug for MirrorStream {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("MirrorStream").finish()
    }
}

impl Read for MirrorStream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self.0.inner.read(buf) {
            Err(error)
                if error.kind() == io::ErrorKind::ConnectionAborted
                    && error.to_string().contains("CloseNotify") =>
            {
                Ok(0)
            }
            other => other,
        }
    }
}

impl Write for MirrorStream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

impl ReadWrite for MirrorStream {
    fn socket(&self) -> Option<&std::net::TcpStream> {
        self.0.inner.get_ref().socket()
    }
}

pub struct Mirror(Arc<ClientConfig>);

static CONFIG: OnceLock<Result<Arc<ClientConfig>, String>> = OnceLock::new();

fn config() -> Result<Arc<ClientConfig>, String> {
    CONFIG
        .get_or_init(|| {
            let roots = crate::roots::root_store(&crate::roots::system_pem()?)?;
            let mut config = ClientConfig::builder_with_provider(
                ureq::rustls::crypto::ring::default_provider().into(),
            )
            .with_protocol_versions(&[&ureq::rustls::version::TLS13, &ureq::rustls::version::TLS12])
            .map_err(|error| error.to_string())?
            .with_root_certificates(roots)
            .with_no_client_auth();
            config.alpn_protocols = vec![b"http/1.1".to_vec()];
            Ok(Arc::new(config))
        })
        .clone()
}

pub fn connector() -> Result<Arc<Mirror>, String> {
    config().map(|held| Arc::new(Mirror(held)))
}

impl TlsConnector for Mirror {
    fn connect(
        &self,
        dns_name: &str,
        mut io: Box<dyn ReadWrite>,
    ) -> Result<Box<dyn ReadWrite>, ureq::Error> {
        let refused = |what: &str, error: &dyn std::fmt::Display| {
            ureq::Error::from(io::Error::other(format!("{what}: {error}")))
        };
        let name = ServerName::try_from(dns_name.to_owned())
            .map_err(|error| refused("tls server name", &error))?;
        let mut session = ClientConnection::new(Arc::clone(&self.0), name)
            .map_err(|error| refused("tls connection creation failed", &error))?;
        session
            .complete_io(&mut io)
            .map_err(|error| refused("tls connection init failed", &error))?;
        Ok(Box::new(MirrorStream(Rewriter::new(StreamOwned::new(
            session, io,
        )))))
    }
}

pub fn agent(proxy: Option<&ureq::Proxy>) -> ureq::Agent {
    let builder = crate::flow::http_builder(proxy);
    match connector() {
        Ok(connector) => builder.tls_connector(connector),
        Err(_) => builder,
    }
    .build()
}

#[cfg(test)]
mod tests {
    use super::*;

    type Res = Result<(), Box<dyn std::error::Error>>;

    const UREQ: &str = "POST /v1internal:loadCodeAssist HTTP/1.1\r\nHost: cloudcode-pa.googleapis.com\r\nUser-Agent: antigravity/cli/1 (x)\r\nAccept: application/json\r\nAuthorization: Bearer t\r\nContent-Type: application/json\r\nContent-Length: 38\r\n\r\n";

    fn recorded_names() -> Result<Vec<String>, Box<dyn std::error::Error>> {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/clients/antigravity_1.5.19.json"
        );
        let recorded: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(path)?)?;
        let request = recorded["requests"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|request| {
                request["path"]
                    .as_str()
                    .is_some_and(|p| p.ends_with("loadCodeAssist"))
            })
            .ok_or("no loadCodeAssist recorded")?;
        Ok(request["headers"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|pair| pair[0].as_str().map(str::to_owned))
            .filter(|name| name != "Accept-Encoding")
            .collect())
    }

    fn names(prelude: &str) -> Vec<String> {
        prelude
            .split("\r\n")
            .skip(1)
            .take_while(|line| !line.is_empty())
            .filter_map(|line| line.split_once(':').map(|(name, _)| name.to_owned()))
            .collect()
    }

    #[test]
    fn the_rewritten_prelude_has_agys_header_order_and_no_accept() -> Res {
        let sent = rewrite_prelude(UREQ).ok_or("no rewrite")?;
        assert_eq!(names(&sent), recorded_names()?);
        assert!(sent.ends_with("\r\n\r\n"));
        assert!(!sent.to_ascii_lowercase().contains("accept"));
        Ok(())
    }

    #[test]
    fn two_requests_on_one_connection_are_each_rewritten_and_their_bodies_pass_whole() -> Res {
        let mut out = Vec::new();
        {
            let mut wire = Rewriter::new(&mut out);
            let body = "x".repeat(38);
            for _ in 0..2 {
                wire.write_all(UREQ.as_bytes())?;
                wire.write_all(body.as_bytes())?;
                wire.flush()?;
            }
        }
        let text = String::from_utf8(out)?;
        let heads: Vec<&str> = text.split("\r\n\r\n").collect();
        assert_eq!(heads.len(), 3, "{text}");
        assert_eq!(names(&format!("{}\r\n\r\n", heads[0])), recorded_names()?);
        assert!(heads[1].starts_with(&"x".repeat(38)));
        assert!(heads[1].contains("POST /v1internal"), "{text}");
        Ok(())
    }

    #[test]
    fn a_prelude_split_across_writes_and_a_chunked_request_survive() -> Res {
        let mut out = Vec::new();
        {
            let mut wire = Rewriter::new(&mut out);
            let (first, second) = UREQ.split_at(30);
            wire.write_all(first.as_bytes())?;
            wire.write_all(second.as_bytes())?;
            wire.write_all(&[b'y'; 38])?;
        }
        assert!(String::from_utf8(out)?.contains("Content-Length: 38\r\nAuthorization"));
        let mut chunked = Vec::new();
        {
            let mut wire = Rewriter::new(&mut chunked);
            wire.write_all(b"POST / HTTP/1.1\r\nHost: a\r\nTransfer-Encoding: chunked\r\n\r\n")?;
            wire.write_all(b"5\r\nhello\r\n0\r\n\r\n")?;
        }
        assert!(String::from_utf8(chunked)?.ends_with("5\r\nhello\r\n0\r\n\r\n"));
        Ok(())
    }

    #[test]
    fn only_the_cloud_code_hosts_are_mirrored() {
        assert!(mirrored(
            "https://daily-cloudcode-pa.googleapis.com/v1internal:x"
        ));
        assert!(mirrored("https://cloudcode-pa.googleapis.com:443/v1"));
        assert!(!mirrored("https://api.anthropic.com/v1/messages"));
        assert!(!mirrored("https://oauth2.googleapis.com/token"));
    }
}
