//! A watch is a signed position in the durable message log. Its answer is
//! the first subsequent record, so retries, restarts and replica changes
//! resolve to the same event. No detached worker or held lease is needed.
use super::{Endpoint, INTERNAL, INVALID, Reply, error, success};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD as BASE64};
use chrono::{DateTime, Utc};
use comitia_service::Error;
use ring::hmac;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

const WATCH: &str = "watch_conversation";
const GUIDE: &str = "ask_guidance";
const WATCH_TTL: i64 = 3_600_000;
const FORM_TTL: i64 = 300_000;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Handle {
    tool: String,
    context: String,
    created: i64,
    after: u64,
    nonce: String,
}

// The MAC binds responses to one credential and protocol purpose. A bearer
// holder is also the caller and can construct its own state. State never
// authenticates a person or confers access. All reads and writes require
// normal credential and grant checks in the service, including on retries.
fn key(endpoint: &Endpoint<'_>) -> hmac::Key {
    let token = match endpoint {
        Endpoint::Stdio(remote) => match remote.credential {
            crate::Credential::Bearer(token) => token,
            crate::Credential::Machine(machine) => machine.handle_key(),
        },
        Endpoint::Http(_, token) => token,
    };
    let key = hmac::Key::new(hmac::HMAC_SHA256, token.as_bytes());
    hmac::Key::new(
        hmac::HMAC_SHA256,
        hmac::sign(&key, b"comitia.mcp.handle.v1").as_ref(),
    )
}

impl Handle {
    fn new(tool: &str, cid: &str, after: u64) -> Self {
        Self {
            tool: tool.into(),
            context: cid.into(),
            created: Utc::now().timestamp_millis(),
            after,
            nonce: format!("{:032x}", rand::random::<u128>()),
        }
    }

    fn sign(&self, endpoint: &Endpoint<'_>) -> String {
        let bytes = serde_json::to_vec(self).expect("serializable handle");
        let tag = hmac::sign(&key(endpoint), &bytes);
        format!("{}.{}", BASE64.encode(bytes), BASE64.encode(tag))
    }

    fn verify(endpoint: &Endpoint<'_>, value: &Value, purpose: &str, ttl: i64) -> Option<Self> {
        let encoded = value.as_str().filter(|s| s.len() <= 512)?;
        let (raw, mac) = encoded.split_once('.')?;
        let bytes = BASE64.decode(raw).ok()?;
        let tag = BASE64.decode(mac).ok()?;
        hmac::verify(&key(endpoint), &bytes, &tag).ok()?;
        let handle: Self = serde_json::from_slice(&bytes).ok()?;
        let age = Utc::now().timestamp_millis().checked_sub(handle.created)?;
        if handle.tool != purpose || !(-5000..ttl).contains(&age) {
            return None;
        }
        Some(handle)
    }

    fn working(&self, id: &str) -> Value {
        let created =
            DateTime::from_timestamp_millis(self.created).expect("validated creation time");
        json!({"taskId":id, "status":"working","createdAt":created,"lastUpdatedAt":created,
            "ttlMs":WATCH_TTL, "pollIntervalMs":5000})
    }
}

pub(super) async fn watch(endpoint: &Endpoint<'_>, cid: &str) -> Result<Value, Error> {
    let mark = endpoint
        .call("contexts/changes", json!({"context_id":cid}))
        .await?;
    let handle = Handle::new(
        WATCH,
        cid,
        mark["sequence"].as_u64().ok_or(Error::Internal)?,
    );
    let mut task = handle.working(&handle.sign(endpoint));
    task["resultType"] = json!("task");
    Ok(task)
}

// A signed watch identifies a log position, never a Comitia task lease.
// Validate access before acknowledging the subscription and again at delivery.
pub(in crate::mcp) async fn subscribe(
    endpoint: &Endpoint<'_>,
    id: &Value,
) -> Option<(String, u64)> {
    let h = Handle::verify(endpoint, id, WATCH, WATCH_TTL)?;
    endpoint
        .call("contexts/changes", json!({"context_id":h.context}))
        .await
        .ok()?;
    Some((h.context, h.after))
}

pub(in crate::mcp) async fn completion(
    endpoint: &Endpoint<'_>,
    id: Value,
    cid: String,
    after: u64,
) -> Result<Value, Error> {
    let params = json!({"taskId":id});
    loop {
        // Wait on the same replay filter used by tasks/get, including skipped renewals.
        endpoint
            .call(
                "messages/wait",
                json!({"context_id":cid,"after":after,"limit":1,"timeout_seconds":30}),
            )
            .await?;
        let mut state = task(endpoint, "tasks/get", &params)
            .await
            .map_err(|_| Error::Forbidden)?;
        if state["status"] == "completed" {
            state
                .as_object_mut()
                .ok_or(Error::Internal)?
                .remove("resultType");
            return Ok(state);
        }
    }
}

pub(super) async fn task(endpoint: &Endpoint<'_>, method: &str, params: &Value) -> Reply {
    let handle = Handle::verify(endpoint, &params["taskId"], WATCH, WATCH_TTL).ok_or(INVALID)?;
    let id = params["taskId"].as_str().ok_or(INVALID)?;
    if method == "tasks/update" && !params["inputResponses"].is_object() {
        return Err(INVALID);
    }
    let page = endpoint
        .call(
            "messages/replay",
            json!({
                "context_id":handle.context,"after":handle.after,"limit":1
            }),
        )
        .await
        .map_err(|e| {
            if e == Error::Internal {
                INTERNAL
            } else {
                INVALID
            }
        })?;
    if method != "tasks/get" {
        // This watch has no outstanding questions and consumes no resources
        // between polls. Cancellation is advisory. Stop polling to drop it.
        return Ok(json!({"resultType":"complete"}));
    }
    let mut task = handle.working(id);
    task["resultType"] = json!("complete");
    if let Some(record) = page["messages"].as_array().ok_or(INTERNAL)?.first() {
        task["status"] = json!("completed");
        let at = record["created_at"]
            .as_str()
            .and_then(|s| s.parse::<DateTime<Utc>>().ok())
            .ok_or(INTERNAL)?;
        if at.timestamp_millis() > handle.created {
            task["lastUpdatedAt"] = json!(at);
        }
        task["result"] = success(
            "Conversation changed. Replay messages after your cursor.",
            json!({"context_id":handle.context,"sequence":record["sequence"]}),
        );
    }
    Ok(task)
}

pub(super) async fn guide(endpoint: &Endpoint<'_>, cid: &str, params: &Value) -> Reply {
    let access = match endpoint
        .call("contexts/access", json!({"context_id":cid}))
        .await
    {
        Ok(access) if access["can_post"] == true => access,
        Ok(_) => return Ok(error(Error::Forbidden)),
        Err(e) => return Ok(error(e)),
    };
    let Some(state) = params.get("requestState") else {
        if params.get("inputResponses").is_some() {
            return Err(INVALID);
        }
        let handle = Handle::new(GUIDE, cid, 0);
        let sid = access["session_id"].as_str().ok_or(INTERNAL)?;
        return Ok(json!({
            "resultType":"input_required","requestState":handle.sign(endpoint),
            "inputRequests":{"guide":{"method":"elicitation/create","params":{
                "mode":"form","message":format!("Post guidance to Comitia conversation {cid} as session {sid}? All conversation readers will see your text. Keep secrets out."),
                "requestedSchema":{"type":"object","properties":{
                    "guidance":{"type":"string","title":"Guidance for the conversation","minLength":1,"maxLength":2000}
                },"required":["guidance"]}
            }}}
        }));
    };
    let handle = Handle::verify(endpoint, state, GUIDE, FORM_TTL)
        .filter(|h| h.context == cid)
        .ok_or(INVALID)?;
    let response = &params["inputResponses"]["guide"];
    match response["action"].as_str() {
        Some("decline" | "cancel") => {
            return Ok(success("No guidance sent.", json!({"sent":false})));
        }
        Some("accept") => (),
        _ => return Err(INVALID),
    }
    let body = response["content"]["guidance"]
        .as_str()
        .filter(|s| !s.trim().is_empty() && s.chars().count() <= 2000 && !s.contains('\0'))
        .ok_or(INVALID)?;
    // No structured envelope, approval, role change or implicit command.
    let msg = json!({"context_id":cid,"message":{
        "body":body,"dedupe_key":format!("guidance-{}",handle.nonce)
    }});
    Ok(match endpoint.call("messages/append", msg).await {
        Ok(out) => success(
            "Posted guidance.",
            json!({"sent":true,"sequence":out["message"]["sequence"]}),
        ),
        Err(e) => error(e),
    })
}

#[test]
fn expiry_and_purpose() {
    let remote = crate::Remote::new("https://example.org", "test-token").unwrap();
    let endpoint = Endpoint::Stdio(&remote);
    let mut handle = Handle::new(GUIDE, "0123456789abcdef0123456789abcdef", 0);
    let signed = json!(handle.sign(&endpoint));
    assert!(Handle::verify(&endpoint, &signed, GUIDE, FORM_TTL).is_some());
    assert!(Handle::verify(&endpoint, &signed, WATCH, WATCH_TTL).is_none());
    handle.created -= FORM_TTL + 1;
    let expired = json!(handle.sign(&endpoint));
    assert!(Handle::verify(&endpoint, &expired, GUIDE, FORM_TTL).is_none());
}
