//! An update is only a hint to replay. No pending queue, cursor mutations,
//! message bodies, or DB transactions remain while a client is slow.
use super::*;
use axum::response::{
    IntoResponse, Response, Sse,
    sse::{Event, KeepAlive},
};
use comitia_telemetry::Telemetry;
use futures_util::{
    StreamExt,
    stream::{self, BoxStream},
};
use std::{
    collections::BTreeMap,
    convert::Infallible,
    sync::{LazyLock, Mutex},
    time::Duration,
};
use tokio::sync::broadcast;

const SUB: &str = "io.modelcontextprotocol/subscriptionId";
const LIMIT: usize = 8;
static DRAIN: LazyLock<broadcast::Sender<()>> = LazyLock::new(|| broadcast::channel(1).0);
pub(crate) fn shutdown() {
    let _ = DRAIN.send(());
}

// The socket pool has 128 slots. Leave capacity for normal API calls.
static SLOTS: Mutex<BTreeMap<[u8; 32], usize>> = Mutex::new(BTreeMap::new());
struct Slot([u8; 32]);
impl Slot {
    fn acquire(token: &str, telemetry: &Telemetry) -> Option<Self> {
        let key = ring::digest::digest(&ring::digest::SHA256, token.as_bytes())
            .as_ref()
            .try_into()
            .ok()?;
        let mut slots = SLOTS.lock().ok()?;
        if slots.values().sum::<usize>() >= 32 || slots.get(&key).copied().unwrap_or(0) >= 4 {
            telemetry.refused_subscription();
            return None;
        }
        *slots.entry(key).or_default() += 1;
        Some(Self(key))
    }
}
impl Drop for Slot {
    fn drop(&mut self) {
        if let Ok(mut slots) = SLOTS.lock()
            && let Some(n) = slots.get_mut(&self.0)
        {
            *n -= 1;
            if *n == 0 {
                slots.remove(&self.0);
            }
        }
    }
}

#[derive(Clone)]
enum Source<'a> {
    Local(comitia_service::Service, String),
    Remote(&'a Remote<'a>),
}
impl Source<'_> {
    fn endpoint(&self) -> Endpoint<'_> {
        match self {
            Self::Local(service, token) => Endpoint::Http(service, token),
            Self::Remote(remote) => Endpoint::Stdio(remote),
        }
    }

    async fn tail(
        &self,
        cid: &str,
        after: Option<u64>,
    ) -> Result<(u64, Option<chrono::DateTime<chrono::Utc>>), Error> {
        let mut args = json!({"context_id":cid});
        if let Some(seq) = after {
            args["after"] = json!(seq);
            args["timeout_seconds"] = json!(30);
        }
        let status = self.endpoint().call("contexts/changes", args).await?;
        let sequence = status["sequence"].as_u64().ok_or(Error::Internal)?;
        let created = status["created_at"].as_str().and_then(|at| at.parse().ok());
        Ok((sequence, created))
    }
}

fn complete(id: &Value) -> Value {
    response(id, json!({"_meta":{(SUB):id}}), true)
}

struct Change {
    sequence: u64,
    uri: String,
    skipped: u64,
    created: Option<chrono::DateTime<chrono::Utc>>,
}

impl Change {
    fn delay(&self) -> Duration {
        self.created
            .and_then(|start| (chrono::Utc::now() - start).to_std().ok())
            .unwrap_or_default()
    }
}

fn watch<'a>(source: Source<'a>, uri: String, after: u64) -> BoxStream<'a, Result<Change, Error>> {
    stream::unfold((source, uri, after), |(source, uri, seq)| async move {
        let mut after = seq;
        let cid = resources::parse(&uri)?.0;
        loop {
            let seen = source.tail(cid, Some(after)).await;
            let event = match seen {
                Ok((n, _)) if n == after => continue,
                Ok((n, created)) => {
                    let skipped = n.saturating_sub(after).saturating_sub(1);
                    after = n;
                    Ok(Change {
                        sequence: n,
                        uri: uri.clone(),
                        created,
                        skipped,
                    })
                }
                Err(error) => Err(error),
            };
            return Some((event, (source, uri, after)));
        }
    })
    .boxed()
}

enum Update {
    Resource(Change),
    Task(Value),
}

async fn open<'a>(
    source: Source<'a>,
    input: &Value,
    metrics: Option<comitia_telemetry::Subscription>,
) -> Result<BoxStream<'a, Value>, Value> {
    let id = input["id"].clone();
    let filter = &input["params"]["notifications"];
    let invalid = || failure(&id, -32602, "invalid notification filter");
    if !filter.is_object()
        || [
            "toolsListChanged",
            "promptsListChanged",
            "resourcesListChanged",
        ]
        .iter()
        .any(|k| filter.get(*k).is_some_and(|v| !v.is_boolean()))
    {
        return Err(invalid());
    }
    if filter.get("taskIds").is_some()
        && !input["params"]["_meta"][protocol::CAPS]["extensions"]["io.modelcontextprotocol/tasks"]
            .is_object()
    {
        let mut err = failure(&id, -32021, "missing tasks capability");
        err["error"]["data"] =
            json!({"requiredCapabilities":{"extensions":{"io.modelcontextprotocol/tasks":{}}}});
        return Err(err);
    }
    let mut accepted = Vec::new();
    let mut watches = Vec::new();
    if let Some(uris) = filter.get("resourceSubscriptions") {
        let uris = uris
            .as_array()
            .filter(|v| v.len() <= LIMIT)
            .ok_or_else(invalid)?;
        for value in uris {
            let uri = value.as_str().ok_or_else(invalid)?;
            let Some((cid, "messages" | "tasks")) = resources::parse(uri) else {
                continue;
            };
            if accepted.contains(value) {
                continue;
            }
            if let Ok((after, _)) = source.tail(cid, None).await {
                accepted.push(value.clone());
                watches.push(
                    watch(source.clone(), uri.to_owned(), after)
                        .map(|result| result.map(Update::Resource))
                        .boxed(),
                );
            }
        }
    }
    let mut honored = json!({});
    if !accepted.is_empty() {
        honored["resourceSubscriptions"] = json!(accepted);
    }
    if let Some(ids) = filter.get("taskIds") {
        let ids = ids
            .as_array()
            .filter(|v| v.len() + watches.len() <= LIMIT)
            .ok_or_else(invalid)?;
        let mut tasks = Vec::new();
        for task in ids {
            if !task.is_string() {
                return Err(invalid());
            }
            if tasks.contains(task) {
                continue;
            }
            if let Some((cid, after)) = extensions::subscribe(&source.endpoint(), task).await {
                tasks.push(task.clone());
                let handle = task.clone();
                let source = source.clone();
                watches.push(
                    stream::once(async move {
                        extensions::completion(&source.endpoint(), handle, cid, after)
                            .await
                            .map(Update::Task)
                    })
                    .boxed(),
                );
            }
        }
        if !tasks.is_empty() {
            honored["taskIds"] = json!(tasks);
        }
    }
    let ack = json!({"jsonrpc":"2.0","method":"notifications/subscriptions/acknowledged",
        "params":{"_meta":{(SUB):id},"notifications":honored}});
    let changes = stream::select_all(watches);
    let updates = stream::unfold(
        (changes, id, metrics, false),
        |(mut changes, id, metrics, closed)| async move {
            if closed {
                return None;
            }
            let (reply, end) = match changes.next().await {
                Some(Ok(Update::Task(mut state))) => {
                    state["_meta"][SUB] = id.clone();
                    (
                        json!({"jsonrpc":"2.0","method":"notifications/tasks","params":state}),
                        false,
                    )
                }
                Some(Ok(Update::Resource(change))) => {
                    let reply = json!({"jsonrpc":"2.0","method":"notifications/resources/updated",
                    "params":{"_meta":{(SUB):id},"uri":change.uri}});
                    if let Some(m) = &metrics {
                        m.dispatched(change.delay(), change.skipped);
                    }
                    (reply, false)
                }
                _ => (complete(&id), true),
            };
            Some((reply, (changes, id, metrics, end)))
        },
    );
    Ok(stream::once(async move { ack }).chain(updates).boxed())
}

pub(super) async fn stdio<'a>(
    remote: &'a Remote<'a>,
    input: &Value,
) -> Result<BoxStream<'a, Value>, Value> {
    open(Source::Remote(remote), input, None).await
}

pub(super) async fn http(
    service: &comitia_service::Service,
    token: &str,
    input: &Value,
    telemetry: &Telemetry,
) -> Result<Response, Value> {
    let id = input["id"].clone();
    let slot = Slot::acquire(token, telemetry)
        .ok_or_else(|| failure(&id, -32000, "subscription limit reached"))?;
    let reconnect = input["params"]["_meta"]["comitia.dev/reconnect"] == true;
    let feed = open(
        Source::Local(service.clone(), token.into()),
        input,
        telemetry.subscription(reconnect),
    )
    .await?;
    Ok(events(feed, complete(&id), slot))
}

/// Same-origin inspector adapter. Only the sequence number crosses this stream.
/// The browser always reloads data through its normal authorized REST requests.
pub(crate) async fn inspector_stream(
    service: &comitia_service::Service,
    token: &str,
    input: &Value,
    telemetry: &Telemetry,
) -> Result<Response, Error> {
    let cid = input["context_id"]
        .as_str()
        .filter(|v| resources::context_id(v))
        .ok_or(Error::Invalid)?;
    if input
        .as_object()
        .is_none_or(|m| m.keys().any(|k| k != "context_id" && k != "reconnect"))
    {
        return Err(Error::Invalid);
    }
    let source = Source::Local(service.clone(), token.into());
    let (tail, _) = source.tail(cid, None).await?;
    let Some(slot) = Slot::acquire(token, telemetry) else {
        return Ok(axum::http::StatusCode::TOO_MANY_REQUESTS.into_response());
    };
    let metrics = telemetry.subscription(input["reconnect"] == true);
    let watch = watch(source, format!("comitia://contexts/{cid}/messages"), tail);
    let updates = watch.map(move |change| match change {
        Ok(change) => {
            if let Some(m) = &metrics {
                m.dispatched(change.delay(), change.skipped);
            }
            json!({"sequence":change.sequence})
        }
        Err(_) => json!({"closed":true}),
    });
    let welcome = stream::once(async move { json!({"sequence":tail}) });
    Ok(events(
        welcome.chain(updates).boxed(),
        json!({"closed":true}),
        slot,
    ))
}

fn events(feed: BoxStream<'static, Value>, end: Value, slot: Slot) -> Response {
    // Rotate before the socket deadline. Heartbeats keep proxy buffers moving.
    let stop = DRAIN.subscribe();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(55);
    let stream = stream::unfold(
        (feed, end, false, slot, stop),
        move |(mut feed, end, closed, slot, mut stop)| async move {
            if closed {
                return None;
            }
            let value = tokio::select! {
                item=feed.next()=>item?,
                _=tokio::time::sleep_until(deadline)=>end.clone(),
                _=stop.recv()=>end.clone(),
            };
            let closed = value == end;
            let event = Event::default().data(value.to_string());
            Some((Ok::<_, Infallible>(event), (feed, end, closed, slot, stop)))
        },
    );
    (
        [("x-accel-buffering", "no")],
        Sse::new(stream).keep_alive(KeepAlive::new().interval(Duration::from_secs(12))),
    )
        .into_response()
}
