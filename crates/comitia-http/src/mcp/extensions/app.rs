use super::{Endpoint, success};
use comitia_service::Error;
use serde_json::{Value, json};

pub(super) const MIME: &str = "text/html;profile=mcp-app";
pub(super) const URI: &str = "ui://comitia/conversation";

pub(super) async fn view(endpoint: &Endpoint<'_>, cid: &str) -> Result<Value, Error> {
    let tail = endpoint
        .call("contexts/changes", json!({"context_id":cid}))
        .await?;
    let sequence = tail["sequence"].as_u64().ok_or(Error::Internal)?;
    let page = endpoint
        .call(
            "messages/replay",
            json!({
                "context_id":cid, "after":sequence.saturating_sub(10), "limit":10
            }),
        )
        .await?;
    let mut messages = vec![];
    for message in page["messages"].as_array().ok_or(Error::Internal)? {
        let body = message["body"].as_str().unwrap_or_default();
        let mut preview: String = body.chars().take(2000).collect();
        if preview.len() < body.len() {
            preview.push('…');
        }
        messages.push(json!({
            "sequence":message["sequence"], "sender":message["session_id"],
            "created_at":message["created_at"], "body":preview,
            "schema":message["envelope"]["schema"]
        }));
    }
    Ok(success(
        "Conversation preview. Use replay_messages for complete records.",
        json!({"context_id":cid,"messages":messages}),
    ))
}
