//! MCP over credential-bound stdio or stateless HTTP with per-request authentication.
//! The tool registry is also the argument allowlist for outbound calls.
use super::{Remote, server::classification, wire};
use comitia_service::Error;
use serde_json::{Value, json};
use std::io;
use tokio::io::{
    AsyncBufRead, AsyncBufReadExt, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader,
};

mod extensions;
mod protocol;
mod resources;
mod sessions;
mod stdio;
mod subscriptions;
pub(super) use protocol::http;
use protocol::{VERSIONS, response};
pub(super) use stdio::run;
pub(super) use subscriptions::{inspector_stream, shutdown};

pub(super) const PROTOCOL: &str = "2025-06-18";

struct Tool {
    name: &'static str,
    route: &'static str,
    description: &'static str,
    required: &'static str,
    optional: &'static str,
}
const fn tool(
    name: &'static str,
    route: &'static str,
    description: &'static str,
    required: &'static str,
    optional: &'static str,
) -> Tool {
    Tool {
        name,
        route,
        description,
        required,
        optional,
    }
}

const READ_FIELDS: &str = "after max_bytes page agent_instance for_instance from_instance task_id schema schemas from_session reply_to thread_id from_cursor exclude_self strict_recipients";
const TOOLS: &[Tool] = &[
    tool(
        "delegate_session",
        "sessions/delegate",
        "Issue a restricted session into a private file. Never read credentials into a prompt.",
        "name ttl_seconds grants",
        "",
    ),
    tool(
        "revoke_session",
        "sessions/revoke",
        "Revoke a session and its descendants.",
        "session_id",
        "",
    ),
    tool(
        "grant_context",
        "grants/create",
        "Grant permissions in a conversation within your own authority.",
        "session_id context_id permissions ttl_seconds",
        "",
    ),
    tool(
        "revoke_grant",
        "grants/revoke",
        "Revoke a grant and its descendants.",
        "grant_id",
        "",
    ),
    tool(
        "storage_status",
        "storage_status",
        "Administrator-only rolled-back write probe and process-local write counters.",
        "",
        "",
    ),
    tool(
        "server_info",
        "server_info",
        "Discover server version and capabilities.",
        "",
        "",
    ),
    tool(
        "list_instances",
        "instances/list",
        "List self-reported process activity and resume metadata. Activity does not prove liveness.",
        "context_id",
        "limit page after_id",
    ),
    tool(
        "set_instance_resume",
        "instances/resume",
        "Record nonsecret resume metadata for this instance. Never include a credential.",
        "context_id resume",
        "agent_instance",
    ),
    tool(
        "get_context",
        "contexts/get",
        "Read a conversation's metadata.",
        "context_id",
        "",
    ),
    tool(
        "list_contexts",
        "contexts/list",
        "List readable conversations.",
        "",
        "after_id limit",
    ),
    tool(
        "create_context",
        "contexts/create-child",
        "Create a private child unless parent_readable is enabled.",
        "parent_context_id name",
        "task_id parent_readable",
    ),
    tool(
        "list_child_contexts",
        "contexts/children",
        "List child metadata without gaining read access.",
        "parent_context_id",
        "after_id limit",
    ),
    tool(
        "archive_context",
        "contexts/archive",
        "Archive a conversation and stop writes.",
        "context_id",
        "",
    ),
    tool(
        "list_participants",
        "participants/list",
        "Find active readable sessions for addressing messages.",
        "context_id",
        "limit page after_id",
    ),
    tool(
        "add_reference",
        "references/add",
        "Store a URI as metadata without fetching it.",
        "context_id kind uri",
        "",
    ),
    tool(
        "list_references",
        "references/list",
        "List references with continuation cursor.",
        "context_id",
        "after_id limit",
    ),
    tool(
        "list_message_schemas",
        "messages/schemas/list",
        "List message contracts with payload schemas, requirements and examples.",
        "",
        "",
    ),
    tool(
        "get_message_schema",
        "messages/schemas/get",
        "Read one versioned message contract. Task events are server-generated.",
        "schema",
        "",
    ),
    tool(
        "get_message",
        "messages/get",
        "Read one message.",
        "context_id message_id",
        "",
    ),
    tool(
        "send_message",
        "messages/append",
        "Post with a stable deduplication key. All context readers can read addressed messages.",
        "context_id dedupe_key",
        "body recipient_instances recipient_session_ids envelope agent_instance task_fence",
    ),
    tool(
        "replay_messages",
        "messages/replay",
        "Replay messages after a sequence without advancing the cursor.",
        "context_id",
        "limit",
    ),
    tool(
        "wait_messages",
        "messages/wait",
        "Wait up to 60 seconds for matching messages.",
        "context_id",
        "timeout_seconds",
    ),
    tool(
        "ack_messages",
        "messages/ack",
        "Acknowledge through an inclusive sequence after handling messages.",
        "context_id sequence",
        "agent_instance",
    ),
    tool(
        "message_cursor",
        "messages/cursor",
        "Read the caller's acknowledgement sequence.",
        "context_id",
        "agent_instance",
    ),
    tool(
        "create_task",
        "tasks/create",
        "Create a task.",
        "context_id title",
        "body operation_id",
    ),
    tool("get_task", "tasks/get", "Read a task.", "task_id", ""),
    tool(
        "list_tasks",
        "tasks/list",
        "List tasks in a readable conversation.",
        "context_id",
        "status limit page after_id claimable owner_session owner_instance mine",
    ),
    tool(
        "claim_task",
        "tasks/claim",
        "Acquire a lease. Keep Token and Task.LeaseVersion private.",
        "task_id",
        "lease_seconds open_ended agent_instance operation_id",
    ),
    tool(
        "recover_claim",
        "tasks/recover",
        "Rotate a lost token for your live lease.",
        "task_id lease_version",
        "agent_instance",
    ),
    tool(
        "renew_task",
        "tasks/renew",
        "Renew a lease and replace both token and version.",
        "task_id claim_token lease_version",
        "operation_id lease_seconds open_ended",
    ),
    tool(
        "complete_task",
        "tasks/complete",
        "Complete your task with the latest token and version.",
        "task_id claim_token lease_version",
        "",
    ),
    tool(
        "release_task",
        "tasks/release",
        "Return a leased task to pending.",
        "task_id lease_version",
        "claim_token",
    ),
    tool(
        "fail_task",
        "tasks/fail",
        "Fail a leased task permanently.",
        "task_id lease_version claim_token reason",
        "operation_id",
    ),
    tool(
        "cancel_task",
        "tasks/cancel",
        "Cancel a task with a live claim or administrative authority.",
        "task_id lease_version",
        "claim_token reason operation_id",
    ),
];

impl Tool {
    fn fields(&self) -> impl Iterator<Item = &'static str> {
        let filters = if matches!(self.name, "replay_messages" | "wait_messages") {
            READ_FIELDS
        } else {
            ""
        };
        [self.required, self.optional, filters, "compact"]
            .into_iter()
            .flat_map(str::split_ascii_whitespace)
    }

    fn instance_object(&self) -> bool {
        matches!(
            self.name,
            "send_message" | "claim_task" | "recover_claim" | "set_instance_resume"
        )
    }

    fn describe(&self) -> Value {
        let mut properties = json!({});
        for key in self.fields() {
            properties[key] = match key {
                "permissions" => sessions::permission_schema(),
                "grants" => {
                    json!({"type":"array","minItems":1,"items":{"type":"object","properties":{
                    "context_id":{"type":"string"},"permissions":sessions::permission_schema(),"ttl_seconds":{"type":"integer","minimum":1}},
                    "required":["context_id","permissions","ttl_seconds"],"additionalProperties":false}})
                }
                "ttl_seconds" => json!({"type":"integer","minimum":1}),
                "limit" | "after" | "max_bytes" | "sequence" | "lease_version"
                | "lease_seconds" => json!({"type":"integer"}),
                "timeout_seconds" => json!({"type":"number"}),
                "parent_readable" | "page" | "compact" | "open_ended" | "mine" | "claimable"
                | "exclude_self" | "from_cursor" | "strict_recipients" => json!({"type":"boolean"}),
                "recipient_instances" | "recipient_session_ids" | "schemas" => {
                    json!({"type":"array","items":{"type":"string"}})
                }
                "agent_instance" if self.instance_object() => {
                    json!({"type":"object","properties":{"id":{"type":"string"},"label":{"type":"string"}},"required":["id"],"additionalProperties":false})
                }
                "envelope" | "task_fence" | "resume" => json!({"type":"object"}),
                _ => json!({"type":"string"}),
            };
        }
        let required: Vec<_> = self.required.split_ascii_whitespace().collect();
        json!({"name":self.name,"description":self.description,"inputSchema":{"type":"object",
               "properties":properties,"required":required,"additionalProperties":false}})
    }

    fn request(&self, mut args: Value, defaults: Option<&Value>) -> Result<Value, Error> {
        let map = args.as_object_mut().ok_or(Error::Invalid)?;
        if self
            .required
            .split_ascii_whitespace()
            .any(|k| !map.contains_key(k))
            || map.keys().any(|k| !self.fields().any(|s| s == k))
            || map.remove("compact").is_some_and(|v| !v.is_boolean())
        {
            return Err(Error::Invalid);
        }
        if let Some(instance) = defaults
            && self.fields().any(|s| s == "agent_instance")
        {
            map.entry("agent_instance").or_insert_with(|| {
                if self.instance_object() {
                    instance.clone()
                } else {
                    instance["id"].clone()
                }
            });
        }
        if let Some(value) = map.remove("sequence") {
            map.insert("after".into(), value);
        }
        if self.name == "list_child_contexts"
            && let Some(value) = map.remove("parent_context_id")
        {
            map.insert("context_id".into(), value);
        }
        if matches!(self.name, "claim_task" | "recover_claim")
            && let Some(value) = map.remove("agent_instance")
        {
            map.insert("claim_instance".into(), value);
        }
        if self.name == "set_instance_resume"
            && let Some(value) = map.remove("agent_instance")
        {
            map.insert("instance".into(), value);
        }
        Ok(match self.name {
            "send_message" | "create_task" => {
                let cid = map.remove("context_id").ok_or(Error::Invalid)?;
                let key = if self.name == "send_message" {
                    "message"
                } else {
                    "task"
                };
                json!({"context_id":cid,(key):args})
            }
            "create_context" => json!({"child_context":args}),
            "add_reference" => json!({"reference":args}),
            _ => args,
        })
    }

    async fn call(
        &self,
        endpoint: &Endpoint<'_>,
        args: Value,
        defaults: Option<&Value>,
    ) -> Result<Value, Error> {
        let request = self.request(args, defaults)?;
        if self.name == "delegate_session" {
            let Endpoint::Stdio(remote) = endpoint else {
                return Err(Error::Forbidden);
            };
            return sessions::delegate(remote, request).await;
        }
        let request = if self.name == "grant_context" {
            sessions::grant(request)?
        } else {
            request
        };
        let response = match endpoint {
            Endpoint::Stdio(remote) => remote.call(self.route, request).await?,
            Endpoint::Http(service, token) => service.call(token, self.route, request).await?,
        };
        // CLI/MCP keep v1 record names independently of negotiated REST spelling.
        let mut result = wire::translate(self.route, response, false)?;
        match self.name {
            "message_cursor" => {
                Ok(json!({"sequence":result["cursor"].as_i64().ok_or(Error::Internal)?}))
            }
            "revoke_session" | "revoke_grant" | "ack_messages" | "set_instance_resume" => {
                Ok(json!({"ok":true}))
            }
            "archive_context" => Ok(json!({"archived":true})),
            _ => {
                let object = result.as_object_mut().ok_or(Error::Internal)?;
                if object.len() != 1 {
                    return Err(Error::Internal);
                }
                Ok(object.values_mut().next().unwrap().take())
            }
        }
    }
}

fn failure(id: &Value, code: i64, message: &str) -> Value {
    json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}})
}

enum Endpoint<'a> {
    Stdio(&'a Remote<'a>),
    Http(&'a comitia_service::Service, &'a str),
}

impl Endpoint<'_> {
    async fn call(&self, route: &str, body: Value) -> Result<Value, Error> {
        match self {
            Self::Stdio(remote) => remote.call(route, body).await,
            Self::Http(service, token) => service.call(token, route, body).await,
        }
    }
}

async fn frame(
    endpoint: Endpoint<'_>,
    input: &Value,
    defaults: Option<&Value>,
    modern: bool,
) -> Option<Value> {
    let tools = || {
        TOOLS.iter().filter(|tool| {
            tool.name != "delegate_session"
                || matches!(endpoint, Endpoint::Stdio(remote)
                if matches!(remote.credential, crate::Credential::Bearer(_)))
        })
    };
    let id = &input["id"];
    input.get("id")?; // A notification never dispatches a tool.
    let params = &input["params"];
    let method = input["method"].as_str()?;
    if modern && let Some(result) = extensions::dispatch(&endpoint, input).await {
        return Some(match result {
            Ok(value) => response(id, value, true),
            Err((code, message)) => {
                let mut reply = failure(id, code, message);
                if code == -32021 {
                    reply["error"]["data"] = extensions::required(params);
                }
                reply
            }
        });
    }
    let mut result = match method {
        "ping" => json!({}),
        "initialize" if !modern => {
            let Some(version) = params["protocolVersion"].as_str().filter(|v| !v.is_empty()) else {
                return Some(failure(id, -32602, "invalid params"));
            };
            let version = if version == VERSIONS[1] {
                version
            } else {
                PROTOCOL
            };
            json!({"protocolVersion":version,"capabilities":{"tools":{},"resources":{}},
                "serverInfo":protocol::server_info()})
        }
        "server/discover" => {
            let mut capabilities = json!({"tools":{},"resources":{"subscribe":true}});
            if modern {
                extensions::advertise(&mut capabilities);
            }
            json!({"supportedVersions":VERSIONS,"capabilities":capabilities,"serverInfo":protocol::server_info()})
        }
        "resources/list" | "resources/templates/list" | "resources/read" => {
            match resources::request(&endpoint, method, params, modern).await {
                Ok(result) => result,
                Err(Error::Invalid) => return Some(failure(id, -32602, "invalid params")),
                Err(_) => {
                    return Some(failure(
                        id,
                        if modern { -32602 } else { -32002 },
                        "resource unavailable",
                    ));
                }
            }
        }
        "tools/list" => {
            let mut entries = tools().map(Tool::describe).collect::<Vec<_>>();
            if modern {
                extensions::tools(params, &mut entries);
            }
            json!({"tools":entries})
        }
        "tools/call" => {
            let Some(tool) = tools().find(|t| t.name == params["name"]) else {
                return Some(failure(id, -32602, "unknown tool"));
            };
            let args = params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));
            let compact = args["compact"] == true;
            match tool.call(&endpoint, args, defaults).await {
                Ok(value) => {
                    let wrapped = json!({"result":value});
                    let summary = if compact {
                        format!("{} succeeded. Full result in structuredContent.", tool.name)
                    } else {
                        wrapped.to_string()
                    };
                    json!({"content":[{"type":"text","text":summary}],"structuredContent":wrapped,"isError":false})
                }
                Err(error) => {
                    let (_, code) = classification(error);
                    json!({"content":[{"type":"text","text":code}],"structuredContent":{"error":{"code":code,"message":code}},"isError":true})
                }
            }
        }
        _ => return Some(failure(id, -32601, "method not found")),
    };
    if modern
        && matches!(
            method,
            "server/discover"
                | "tools/list"
                | "resources/read"
                | "resources/list"
                | "resources/templates/list"
        )
    {
        result["ttlMs"] = json!(0);
        result["cacheScope"] = json!("private");
    }
    Some(response(id, result, modern))
}

pub async fn mcp(server_url: &str, token: &str) -> Result<(), &'static str> {
    mcp_with_sessions(server_url, token, None).await
}

pub async fn mcp_with_sessions(
    server_url: &str,
    token: &str,
    sessions: Option<&std::path::Path>,
) -> Result<(), &'static str> {
    let mut remote =
        Remote::new(server_url, token).map_err(|_| "invalid MCP server or credential")?;
    remote.sessions = sessions;
    serve_remote(&remote).await
}

pub(super) async fn serve_remote(remote: &Remote<'_>) -> Result<(), &'static str> {
    let defaults=std::env::var("COMITIA_AGENT_INSTANCE").ok().filter(|v|!v.is_empty()).map(|id|{
        json!({"id":id,"label":std::env::var("COMITIA_AGENT_INSTANCE_LABEL").unwrap_or_default()})
    });
    run(
        remote,
        BufReader::new(tokio::io::stdin()),
        tokio::io::stdout(),
        defaults,
    )
    .await
    .map_err(|_| "MCP stream failed")
}
