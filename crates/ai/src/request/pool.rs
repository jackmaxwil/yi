use crate::websocket::{clock, within};

/// Past this a pooled connection is not trusted: a NAT may have dropped it without a FIN.
const KEEP_ALIVE: std::time::Duration = std::time::Duration::from_secs(30);

/// Invariant: a stream can outlive [`KEEP_ALIVE`] and its agent must outlive it, or the socket
/// has no pool to return to; so idle agents are closed only while no stream runs.
pub(super) static STREAMS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

static POOLED: std::sync::Mutex<Vec<Pooled>> = std::sync::Mutex::new(Vec::new());

/// A deadline is built into the agent, so a pool keyed by nothing but idle time handed a fast
/// model's connection the slow model's bound. One slot thrashed two models in one session.
struct Pooled {
    agent: ureq::Agent,
    idle_since: std::time::SystemTime,
    read_timeout: std::time::Duration,
}

// ponytail: a proxied request pools nothing; key the pool by proxy if that path matters.
pub(super) fn stream_agent(
    proxy: Option<&ureq::Proxy>,
    read_timeout: std::time::Duration,
) -> ureq::Agent {
    let builder = ureq::AgentBuilder::new()
        .try_proxy_from_env(false)
        .user_agent(yi_types::USER_AGENT)
        .timeout_connect(std::time::Duration::from_secs(30))
        .timeout_read(read_timeout)
        .timeout_write(read_timeout)
        .interrupt(super::given_up)
        // ureq keeps one idle connection per host by default, so a later turn of the session
        // dialed again: the family's eight live streams is the width worth keeping.
        .max_idle_connections(16)
        .max_idle_connections_per_host(16);
    if let Some(proxy) = proxy {
        return builder.proxy(proxy.clone()).build();
    }
    let Ok(mut pooled) = POOLED.lock() else {
        return builder.build();
    };
    pooled.retain(|held| within(held.idle_since, KEEP_ALIVE));
    if let Some(agent) = pooled
        .iter_mut()
        .find(|held| held.read_timeout == read_timeout)
        .map(|held| {
            held.idle_since = clock();
            held.agent.clone()
        })
    {
        return agent;
    }
    let agent = builder.build();
    if pooled.len() >= POOLED_SLOTS
        && let Some((at, _)) = pooled
            .iter()
            .enumerate()
            .min_by_key(|(_, held)| held.idle_since)
    {
        drop(pooled.swap_remove(at));
    }
    pooled.push(Pooled {
        agent: agent.clone(),
        idle_since: clock(),
        read_timeout,
    });
    agent
}

/// Forgets the agent for `read_timeout`, whose other sockets went silent with the one that did.
pub(super) fn drop_pooled(read_timeout: std::time::Duration) {
    if let Ok(mut pooled) = POOLED.lock() {
        pooled.retain(|held| held.read_timeout != read_timeout);
    }
}

/// Closes the connections no request took for [`KEEP_ALIVE`]; a worker calls it on its tick.
pub fn close_idle() {
    crate::websocket::close_idle();
    if STREAMS.load(std::sync::atomic::Ordering::SeqCst) == 0
        && let Ok(mut pooled) = POOLED.lock()
    {
        pooled.retain(|held| within(held.idle_since, KEEP_ALIVE));
    }
}

/// Two deadlines at once is a session and its summarizer in turn; a third covers a subagent.
const POOLED_SLOTS: usize = 3;

pub(super) fn pooled_idle_from_now(read_timeout: std::time::Duration) {
    if let Ok(mut pooled) = POOLED.lock()
        && let Some(held) = pooled
            .iter_mut()
            .find(|held| held.read_timeout == read_timeout)
    {
        held.idle_since = clock();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::time::Duration;

    /// Dies when an idle provider connection waits for the next request to be closed: a worker
    /// left alone kept its sockets. One whose stream still runs keeps its pool.
    #[test]
    fn a_tick_closes_an_idle_connection_once_no_stream_runs()
    -> Result<(), Box<dyn std::error::Error>> {
        let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
        let url = format!("http://{}/", listener.local_addr()?);
        let server = crate::threads::spawn(move || -> std::io::Result<std::net::TcpStream> {
            let (mut stream, _) = listener.accept()?;
            let _request = stream.read(&mut [0; 4096])?;
            stream.write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\n\r\nok")?;
            Ok(stream)
        });
        let limit = Duration::from_secs(5);
        stream_agent(None, limit).get(&url).call()?.into_string()?;
        let mut stream = server.join().map_err(|_| "the server panicked")??;
        stream.set_read_timeout(Some(Duration::from_millis(200)))?;
        let mut closed = || matches!(stream.read(&mut [0; 1]), Ok(0));
        close_idle();
        assert!(!closed(), "a connection used just now was closed");
        for held in POOLED.lock().map_err(|_| "poisoned")?.iter_mut() {
            held.idle_since = clock().checked_sub(KEEP_ALIVE).ok_or("clock")?;
        }
        let live = crate::slot::Slot::take(&STREAMS);
        close_idle();
        assert!(!closed(), "a running stream lost the pool it returns to");
        drop(live);
        close_idle();
        assert!(closed(), "an idle connection outlived the tick");
        Ok(())
    }
}
