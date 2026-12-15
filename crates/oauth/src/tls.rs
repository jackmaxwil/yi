use std::net::TcpStream;
use std::sync::Arc;
use std::time::Duration;

use rustls::pki_types::ServerName;
use rustls::{
    ClientConfig, ClientConnection, RootCertStore, StreamOwned, crypto::CryptoProvider, version,
};

pub fn provider() -> Arc<CryptoProvider> {
    rustls::crypto::aws_lc_rs::default_provider().into()
}

pub fn client_config(roots: RootCertStore) -> Result<ClientConfig, String> {
    ClientConfig::builder_with_provider(provider())
        .with_protocol_versions(&[&version::TLS13, &version::TLS12])
        .map_err(|error| error.to_string())
        .map(|config| config.with_root_certificates(roots).with_no_client_auth())
}

pub fn agent() -> ureq::AgentBuilder {
    let _ = ureq::rustls::crypto::CryptoProvider::install_default(provider().as_ref().clone());
    ureq::AgentBuilder::new().try_proxy_from_env(false)
}
pub fn negotiated_group(config: Arc<ClientConfig>, host: &str) -> Result<String, String> {
    let host = host.strip_prefix("https://").unwrap_or(host);
    let host = host.split('/').next().unwrap_or(host);
    let (name, port) = host.rsplit_once(':').map_or((host, 443), |(name, port)| {
        (name, port.parse().unwrap_or(443))
    });
    let address = format!("{name}:{port}");
    let socket = std::net::ToSocketAddrs::to_socket_addrs(&address)
        .map_err(|error| error.to_string())?
        .next()
        .ok_or_else(|| format!("no address for {host}"))?;
    let tcp = TcpStream::connect_timeout(&socket, Duration::from_secs(5))
        .map_err(|error| error.to_string())?;
    let timeout = Some(Duration::from_secs(5));
    tcp.set_read_timeout(timeout)
        .map_err(|error| error.to_string())?;
    tcp.set_write_timeout(timeout)
        .map_err(|error| error.to_string())?;
    let name = ServerName::try_from(name.to_owned()).map_err(|error| error.to_string())?;
    let connection = ClientConnection::new(config, name).map_err(|error| error.to_string())?;
    let mut stream = StreamOwned::new(connection, tcp);
    while stream.conn.is_handshaking() {
        stream
            .conn
            .complete_io(&mut stream.sock)
            .map_err(|error| error.to_string())?;
    }
    let group = stream.conn.negotiated_key_exchange_group().map_or_else(
        || "classical key exchange".to_owned(),
        |group| format!("{group:?}"),
    );
    Ok(group)
}
