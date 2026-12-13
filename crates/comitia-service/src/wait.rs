//! Keep the durable read separate from the wakeup. Register before reading
//! so even a write during the read schedules a second, authorized snapshot.
use crate::{Error, Result, Service, decode};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::time::{Duration, Instant, timeout_at};

// Recover from missed notifications, writers on older servers, independent
// SQLite processes and expired grants without relying on notification delivery.
const RECHECK: Duration = Duration::from_secs(1);

pub(crate) fn bucket(context_id: &str) -> u8 {
    Sha256::digest(context_id)[0]
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Changes {
    context_id: String,
    after: Option<u64>,
    timeout_seconds: Option<u64>,
}

impl Service {
    pub(super) async fn wait(&self, raw: &str, route: &str, mut body: Value) -> Result<Value> {
        let (route, after, seconds) = if route == "contexts/changes" {
            let q: Changes = decode(body)?;
            body = json!({"context_id":q.context_id});
            let seconds = if q.after.is_some() {
                q.timeout_seconds.unwrap_or(30).min(60)
            } else {
                0
            };
            (route, q.after, seconds as f64)
        } else {
            let seconds = match body.as_object_mut().unwrap().remove("timeout_seconds") {
                Some(t) => t.as_f64().filter(|v| *v >= 0.0).ok_or(Error::Invalid)?,
                None => 30.,
            };
            ("messages/replay", None, seconds.min(60.0))
        };
        let until = Instant::now() + Duration::from_secs_f64(seconds);
        let cid = body["context_id"].as_str().ok_or(Error::Invalid)?;
        let mut signal = self.3.subscribe(bucket(cid));
        loop {
            let response = self.once(raw, route, body.clone()).await?;
            let unchanged = match after {
                Some(seq) => response["sequence"].as_u64() == Some(seq),
                None => response["messages"]
                    .as_array()
                    .or_else(|| response["page"]["messages"].as_array())
                    .is_some_and(Vec::is_empty),
            };
            if !unchanged || Instant::now() >= until {
                return Ok(response);
            }
            self.3.listen(&self.0);
            let _ = timeout_at(until.min(Instant::now() + RECHECK), signal.changed()).await;
        }
    }
}
