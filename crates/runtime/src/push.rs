//! The host's post to a push gateway, run on a blocking thread so a silent gateway holds no
//! daemon frame.

use std::time::Duration;

/// Per try: a gateway that never answers costs a blocking thread at most twice this.
const DEADLINE: Duration = Duration::from_secs(5);

/// Posts `body` as JSON, following no redirect: only a 2xx is delivered. A transport failure or a
/// 5xx is tried once more, any other answer is final.
pub fn post(gateway: &str, body: &str) -> Result<(), String> {
    match once(gateway, body) {
        Err((true, _)) => once(gateway, body).map_err(|(_, why)| why),
        done => done.map_err(|(_, why)| why),
    }
}

fn once(gateway: &str, body: &str) -> Result<(), (bool, String)> {
    let agent = ureq::AgentBuilder::new()
        .user_agent(yi_types::USER_AGENT)
        .timeout(DEADLINE)
        .redirects(0)
        .build();
    let call = agent.post(gateway).set("content-type", "application/json");
    match call.send_string(body) {
        Ok(answer) if (200..300).contains(&answer.status()) => Ok(()),
        Ok(answer) => Err((
            false,
            format!("the gateway answered HTTP {}", answer.status()),
        )),
        Err(ureq::Error::Status(code, _)) => {
            Err((code >= 500, format!("the gateway answered HTTP {code}")))
        }
        Err(ureq::Error::Transport(transport)) => Err((true, transport.to_string())),
    }
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::mpsc;
    use std::time::Duration;

    type Fallible<T> = Result<T, Box<dyn std::error::Error>>;

    /// A listener that answers each connection with `status` and its extra header line, and
    /// says on the channel that it was reached.
    fn answering(status: &str, header: String) -> Fallible<(String, mpsc::Receiver<()>)> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let url = format!("http://{}/v1/push", listener.local_addr()?);
        let (reached, seen) = mpsc::channel();
        let answer = format!("HTTP/1.1 {status}\r\n{header}content-length: 0\r\n\r\n");
        crate::threads::spawn(move || {
            for mut stream in listener.incoming().flatten() {
                let _ = stream.set_read_timeout(Some(Duration::from_millis(200)));
                let _ = stream.read(&mut [0; 4096]);
                let _ = stream.write_all(answer.as_bytes());
                if reached.send(()).is_err() {
                    break;
                }
            }
        });
        Ok((url, seen))
    }

    /// Dies when a gateway's redirect makes the host post to a second address, or when an
    /// answer outside 2xx reads as delivered.
    #[test]
    fn a_redirect_is_not_followed_and_is_not_delivered() -> Fallible<()> {
        let (elsewhere, reached) = answering("200 OK", String::new())?;
        for status in ["302 Found", "307 Temporary Redirect"] {
            let moved = format!("location: {elsewhere}\r\n");
            // Incident: a dropped receiver shut the listener after one answer, so the client's
            // retry under load met a refused connect instead of the redirect.
            let (gateway, _held) = answering(status, moved)?;
            let posted = super::post(&gateway, "{}");
            let code = status.split(' ').next().unwrap_or_default();
            let said = format!("the gateway answered HTTP {code}");
            assert_eq!(posted, Err(said), "{status}");
        }
        let wait = Duration::from_millis(300);
        assert!(
            reached.recv_timeout(wait).is_err(),
            "a redirect was followed"
        );
        Ok(())
    }
}
