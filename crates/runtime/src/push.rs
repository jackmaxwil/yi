//! The host's post to a push gateway, run on a blocking thread so a silent gateway holds no
//! daemon frame.

use std::time::Duration;

/// Per try: a gateway that never answers costs a blocking thread at most twice this.
const DEADLINE: Duration = Duration::from_secs(5);

/// Posts `body` as JSON; a transport failure or a 5xx is tried once more, any other answer is final.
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
        .build();
    let call = agent.post(gateway).set("content-type", "application/json");
    match call.send_string(body) {
        Ok(_) => Ok(()),
        Err(ureq::Error::Status(code, _)) => {
            Err((code >= 500, format!("the gateway answered HTTP {code}")))
        }
        Err(ureq::Error::Transport(transport)) => Err((true, transport.to_string())),
    }
}
