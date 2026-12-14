//! Desktop's shared feeds: this machine's Desktop puts a feed's rows, the daemon keeps the newest
//! set and tells every other client, and a paired device reads them, read-only.

use std::collections::BTreeMap;

use serde_json::{Value, json};
use tokio::time::{Duration, Instant};
use yi_types::acp_feed::{
    AcpFeed, FEED_GET_METHOD, FEED_METHOD, FEED_PUT_EVERY_MS, FEED_PUT_METHOD, MAX_FEED_ROWS,
    SHARED_FEEDS,
};

use super::{ClientId, Supervisor, error_frame, result_frame};

pub(super) const VERBS: [&str; 2] = [FEED_PUT_METHOD, FEED_GET_METHOD];

/// The newest set of each shared feed, and when each was last put.
#[derive(Default)]
pub(super) struct Shared {
    feeds: BTreeMap<String, AcpFeed>,
    put: BTreeMap<String, Instant>,
}

/// `feed` with at most [`MAX_FEED_ROWS`] rows, the cut said in [`AcpFeed::cut`] for a reader.
fn capped(mut feed: AcpFeed) -> AcpFeed {
    let total = feed.rows.len();
    feed.cut = (total > MAX_FEED_ROWS).then(|| {
        feed.rows.truncate(MAX_FEED_ROWS);
        format!("[… {MAX_FEED_ROWS} of {total} rows (MAX_FEED_ROWS {MAX_FEED_ROWS}); the rest are in Desktop on the host]")
    });
    feed
}

impl Supervisor {
    /// `_yi/feed_put` and `_yi/feed_get`.
    pub(super) fn feed(
        &mut self,
        client: ClientId,
        id: Option<Value>,
        method: &str,
        frame: &Value,
    ) {
        match method {
            FEED_PUT_METHOD => self.feed_put(client, id, frame),
            _ => self.feed_get(client, id, frame),
        }
    }

    fn feed_put(&mut self, client: ClientId, id: Option<Value>, frame: &Value) {
        let refused = self.refuse_peer(client, FEED_PUT_METHOD, "shares this host's Desktop");
        let put: AcpFeed = crate::method::parse(crate::method::params_of(frame));
        let now = Instant::now();
        let every = Duration::from_millis(FEED_PUT_EVERY_MS);
        let soon = self
            .shared
            .put
            .get(&put.feed)
            .is_some_and(|at| now.saturating_duration_since(*at) < every);
        let refused = refused.or_else(|| match (SHARED_FEEDS.contains(&put.feed.as_str()), soon) {
            (false, _) => Some(format!("{FEED_PUT_METHOD}: {:?} is not a shared feed; it shares {SHARED_FEEDS:?}", put.feed)),
            (true, true) => Some(format!(
                "{FEED_PUT_METHOD}: {} was put under FEED_PUT_EVERY_MS ({FEED_PUT_EVERY_MS} ms) ago; send the newest after it",
                put.feed
            )),
            (true, false) => None,
        });
        if let Some(refused) = refused {
            if let Some(id) = id {
                self.send_client(client, error_frame(id, -32602, &refused));
            }
            return;
        }
        let put = capped(AcpFeed { cut: None, ..put });
        self.shared.put.insert(put.feed.clone(), now);
        let note = json!({"jsonrpc": "2.0", "method": FEED_METHOD, "params": &put}).to_string();
        let others: Vec<ClientId> = self
            .clients
            .keys()
            .copied()
            .filter(|other| *other != client)
            .collect();
        for other in others {
            self.send_client(other, note.clone());
        }
        self.shared.feeds.insert(put.feed.clone(), put);
        if let Some(id) = id {
            self.send_client(client, result_frame(id, json!({})));
        }
    }

    fn feed_get(&mut self, client: ClientId, id: Option<Value>, frame: &Value) {
        let Some(id) = id else { return };
        let asked: AcpFeed = crate::method::parse(crate::method::params_of(frame));
        let kept = self.shared.feeds.get(&asked.feed);
        let answer = kept.map_or(Value::Null, |kept| {
            serde_json::to_value(kept).unwrap_or(Value::Null)
        });
        self.send_client(client, result_frame(id, answer));
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};
    use tokio::sync::mpsc;
    use yi_types::acp_feed::MAX_FEED_ROWS;

    use super::super::{Origin, tests::supervisor_with_rows};

    fn put(id: u64, feed: &str, rows: usize) -> Value {
        let rows: Vec<Value> = (0..rows)
            .map(|n| json!({"id": format!("row:{n}")}))
            .collect();
        json!({"jsonrpc": "2.0", "id": id, "method": "_yi/feed_put", "params": {"feed": feed, "rows": rows}})
    }

    fn line(seen: &mut mpsc::Receiver<String>) -> Result<Value, String> {
        let line = seen.try_recv().map_err(|error| error.to_string())?;
        serde_json::from_str(&line).map_err(|error| error.to_string())
    }

    /// Dies when a phone never hears Desktop's language servers, a reader of a long list is not
    /// told what was cut, a put floods the link, or a paired device can write a Mac's panel.
    #[tokio::test]
    async fn a_desktops_feed_reaches_a_phone_capped_and_a_phone_cannot_put_one()
    -> Result<(), String> {
        let mut supervisor = supervisor_with_rows();
        let ((mac, mut mac_seen), (phone, mut phone_seen)) = (mpsc::channel(8), mpsc::channel(8));
        supervisor.clients.extend([(7, mac), (8, phone)]);
        supervisor.origins.insert(7, Origin::Local);
        supervisor
            .origins
            .insert(8, Origin::Peer("phone".to_owned()));

        supervisor
            .handle_client_line(7, put(1, "lsp", MAX_FEED_ROWS + 1))
            .await;
        assert_eq!(line(&mut mac_seen)?["result"], json!({}));
        let heard = line(&mut phone_seen)?;
        assert_eq!(heard["method"], "_yi/feed");
        let rows = heard["params"]["rows"].as_array().map(Vec::len);
        assert_eq!(rows, Some(MAX_FEED_ROWS));
        let cut = heard["params"]["cut"].as_str().unwrap_or_default();
        assert!(
            cut.starts_with("[… 500 of 501 rows (MAX_FEED_ROWS 500)"),
            "{cut}"
        );

        let get =
            json!({"jsonrpc": "2.0", "id": 2, "method": "_yi/feed_get", "params": {"feed": "lsp"}});
        supervisor.handle_client_line(8, get).await;
        assert_eq!(line(&mut phone_seen)?["result"], heard["params"]);

        supervisor.handle_client_line(7, put(3, "lsp", 1)).await;
        let soon = line(&mut mac_seen)?["error"]["message"].clone();
        assert!(
            soon.as_str()
                .is_some_and(|why| why.contains("FEED_PUT_EVERY_MS")),
            "{soon}"
        );
        assert!(phone_seen.try_recv().is_err(), "a refused put was heard");

        supervisor
            .handle_client_line(8, put(4, "debugger", 1))
            .await;
        let refused = line(&mut phone_seen)?["error"]["message"].clone();
        let named = "refused for phone, a paired device";
        assert!(
            refused.as_str().is_some_and(|why| why.contains(named)),
            "{refused}"
        );
        assert!(
            mac_seen.try_recv().is_err(),
            "a phone's put reached the Mac"
        );
        Ok(())
    }
}
