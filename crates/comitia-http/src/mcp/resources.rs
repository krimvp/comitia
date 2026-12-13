//! Fixed URI grammar. No user URI is dereferenced. Every read asks the service.
use super::*;

const PREFIX: &str = "comitia://contexts/";
const KINDS: [&str; 4] = ["context", "messages", "tasks", "participants"];
const PAGE: usize = 25;

pub(super) fn context_id(id: &str) -> bool {
    id.len() == 32
        && id
            .bytes()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
}
pub(super) fn parse(uri: &str) -> Option<(&str, &str)> {
    let (cid, kind) = uri.strip_prefix(PREFIX)?.split_once('/')?;
    (context_id(cid) && KINDS.contains(&kind)).then_some((cid, kind))
}

pub(super) async fn request(
    endpoint: &Endpoint<'_>,
    method: &str,
    params: &Value,
    modern: bool,
) -> Result<Value, Error> {
    if method == "resources/templates/list" {
        return Ok(json!({"resourceTemplates":[]}));
    }
    if method == "resources/list" {
        let cursor = match params.get("cursor") {
            None => "",
            Some(v) => v.as_str().filter(|s| context_id(s)).ok_or(Error::Invalid)?,
        };
        let response = endpoint
            .call("contexts/list", json!({"after_id":cursor,"limit":PAGE+1}))
            .await?;
        let rows = response["contexts"].as_array().ok_or(Error::Internal)?;
        let mut items = Vec::new();
        if modern && cursor.is_empty() {
            extensions::resources(params, &mut items);
        }
        for row in rows.iter().take(PAGE) {
            let id = row["id"].as_str().ok_or(Error::Internal)?;
            let name = row["name"].as_str().ok_or(Error::Internal)?;
            for kind in KINDS {
                items.push(
                    json!({"uri":format!("{PREFIX}{id}/{kind}"),"name":format!("{name} / {kind}"),
                    "mimeType":"application/json"}),
                );
            }
        }
        let mut out = json!({"resources":items});
        if rows.len() > PAGE {
            out["nextCursor"] = rows[PAGE - 1]["id"].clone();
        }
        return Ok(out);
    }
    let uri = params["uri"].as_str().ok_or(Error::Invalid)?;
    let (cid, kind) = parse(uri).ok_or(Error::NotFound)?;
    let content = match kind {
        "messages" => {
            let tail = endpoint
                .call("contexts/changes", json!({"context_id":cid}))
                .await?["sequence"]
                .as_u64()
                .ok_or(Error::Internal)?;
            endpoint.call("messages/replay",json!({"context_id":cid,"after":tail.saturating_sub(25),"limit":25,"page":true})).await?
        }
        "tasks" | "participants" => {
            endpoint
                .call(
                    &format!("{kind}/list"),
                    json!({"context_id":cid,"limit":100,"page":true}),
                )
                .await?
        }
        _ => {
            endpoint
                .call("contexts/get", json!({"context_id":cid}))
                .await?
        }
    };
    Ok(json!({"contents":[{"uri":uri,"mimeType":"application/json","text":content.to_string()}]}))
}
