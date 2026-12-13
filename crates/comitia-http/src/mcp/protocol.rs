//! Keep modern per-request metadata separate from the initialization handshake.
//! A bad version or a contradictory routing header must never fall back to a tool call.
use super::*;
use crate::server::one;
use axum::{
    Json,
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use comitia_telemetry::Telemetry;

pub(super) const MODERN: &str = "2026-07-28";
pub(super) const VERSIONS: [&str; 3] = [MODERN, "2025-11-25", PROTOCOL];
const VERSION: &str = "io.modelcontextprotocol/protocolVersion";
pub(super) const CAPS: &str = "io.modelcontextprotocol/clientCapabilities";

pub(super) fn server_info() -> Value {
    json!({"name":"comitia","version":env!("CARGO_PKG_VERSION")})
}

pub(super) fn response(id: &Value, mut result: Value, modern: bool) -> Value {
    if modern {
        if result.get("resultType").is_none() {
            result["resultType"] = json!("complete");
        }
        result["_meta"]["io.modelcontextprotocol/serverInfo"] = server_info();
    }
    json!({"jsonrpc":"2.0","id":id,"result":result})
}

fn name_matches(value: &str, expected: &str) -> bool {
    if let Some(b64) = value
        .strip_prefix("=?base64?")
        .and_then(|v| v.strip_suffix("?="))
    {
        return STANDARD
            .decode(b64)
            .is_ok_and(|bytes| bytes == expected.as_bytes());
    }
    value == expected
}

pub(super) fn valid_id(id: &Value) -> bool {
    id.is_string() || id.is_i64() || id.is_u64()
}

pub(super) fn validate(input: &Value, headers: Option<&HeaderMap>) -> Result<bool, Value> {
    let id = &input["id"];
    let method = input["method"].as_str();
    if input["jsonrpc"] != "2.0" || method.is_none() || (input.get("id").is_some() && !valid_id(id))
    {
        return Err(failure(&Value::Null, -32600, "invalid request"));
    }
    let params = &input["params"];
    let meta = &params["_meta"];
    let header = headers.and_then(|h| one(h, "mcp-protocol-version"));
    let mismatch = || failure(id, -32020, "header mismatch");
    if headers.is_some_and(|h| h.contains_key("mcp-protocol-version") && header.is_none()) {
        return Err(mismatch());
    }
    let version = meta[VERSION].as_str();
    if meta.get(VERSION).is_some() && version.is_none() {
        return Err(failure(id, -32602, "invalid version"));
    }
    if headers.is_some() && version.is_some() && header != version {
        return Err(mismatch());
    }
    if let Some(requested) = version.or(header)
        && !VERSIONS.contains(&requested)
    {
        let mut reply = failure(id, -32022, "unsupported protocol version");
        reply["error"]["data"] = json!({"supported":VERSIONS,"requested":requested});
        return Err(reply);
    }
    let modern = version.or(header) == Some(MODERN);
    if !modern {
        if meta.get(CAPS).is_some() && version.is_none() {
            return Err(failure(id, -32602, "missing protocol version"));
        }
        return Ok(false);
    }
    if version.is_none() || (input.get("id").is_some() && !meta[CAPS].is_object()) {
        return Err(failure(id, -32602, "missing request metadata"));
    }
    if let Some(h) = headers {
        let field = match method {
            Some("resources/read") => Some("uri"),
            Some("tools/call" | "prompts/get") => Some("name"),
            Some("tasks/get" | "tasks/update" | "tasks/cancel") => Some("taskId"),
            _ => None,
        };
        if one(h, "mcp-method") != method
            || match field {
                Some(key) => !one(h, "mcp-name")
                    .zip(params[key].as_str())
                    .is_some_and(|(v, s)| name_matches(v, s)),
                None => h.contains_key("mcp-name"),
            }
        {
            return Err(mismatch());
        }
    }
    Ok(true)
}

fn json_response(reply: Value, modern: bool) -> Response {
    let status = match reply["error"]["code"].as_i64() {
        Some(-32000) if modern => StatusCode::TOO_MANY_REQUESTS,
        Some(-32601) if modern => StatusCode::NOT_FOUND,
        Some(-32022..=-32020 | -32600 | -32700) => StatusCode::BAD_REQUEST,
        Some(-32602) if modern => StatusCode::BAD_REQUEST,
        _ => StatusCode::OK,
    };
    (status, Json(reply)).into_response()
}

pub(crate) async fn http(
    service: &comitia_service::Service,
    token: &str,
    bytes: &[u8],
    headers: &HeaderMap,
    telemetry: &Telemetry,
) -> Result<Response, Error> {
    // Authenticate even discovery and notifications. Tool calls then check
    // credentials again in the transaction that owns their data.
    service.call(token, "server_info", json!({})).await?;
    let Ok(input) = wire::decode(bytes) else {
        return Ok(json_response(
            failure(&Value::Null, -32700, "parse error"),
            true,
        ));
    };
    let modern = match validate(&input, Some(headers)) {
        Ok(v) => v,
        Err(reply) => return Ok(json_response(reply, true)),
    };
    if modern && input["method"] == "subscriptions/listen" && input.get("id").is_some() {
        if !headers
            .get_all("accept")
            .iter()
            .filter_map(|v| v.to_str().ok())
            .flat_map(|v| v.split(','))
            .any(|v| {
                v.split(';')
                    .next()
                    .is_some_and(|mime| mime.trim().eq_ignore_ascii_case("text/event-stream"))
            })
        {
            return Ok(StatusCode::NOT_ACCEPTABLE.into_response());
        }
        return Ok(
            match subscriptions::http(service, token, &input, telemetry).await {
                Ok(stream) => stream,
                Err(reply) => json_response(reply, true),
            },
        );
    }
    Ok(
        match frame(Endpoint::Http(service, token), &input, None, modern).await {
            Some(reply) => json_response(reply, modern),
            None => StatusCode::ACCEPTED.into_response(),
        },
    )
}
