//! One credential-bound JSON-RPC session over newline-delimited stdio.
//! The tool registry is also the argument allowlist for outbound calls.
use super::{Remote, server::classification, wire};
use comitia_service::Error;
use serde_json::{Value, json};
use std::io;
use tokio::io::{
    AsyncBufRead, AsyncBufReadExt, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader,
};

const PROTOCOL: &str = "2025-06-18";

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
        remote: &Remote<'_>,
        args: Value,
        defaults: Option<&Value>,
    ) -> Result<Value, Error> {
        let response = remote
            .call(self.route, self.request(args, defaults)?)
            .await?;
        // CLI/MCP keep Go record names independently of negotiated REST spelling.
        let mut result = wire::translate(self.route, response, false)?;
        match self.name {
            "message_cursor" => {
                Ok(json!({"sequence":result["cursor"].as_i64().ok_or(Error::Internal)?}))
            }
            "ack_messages" | "set_instance_resume" => Ok(json!({"ok":true})),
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

async fn frame(remote: &Remote<'_>, bytes: &[u8], defaults: Option<&Value>) -> Option<Value> {
    let Ok(input) = wire::decode(bytes) else {
        return Some(failure(&Value::Null, -32700, "parse error"));
    };
    let id = &input["id"];
    if input["jsonrpc"] != "2.0" || !input["method"].is_string() {
        if input["jsonrpc"] == "2.0"
            && (input.get("result").is_some() || input.get("error").is_some())
        {
            return None;
        }
        return Some(failure(&Value::Null, -32600, "invalid request"));
    }
    input.get("id")?; // Notifications have no reply and cannot dispatch writes.
    if !(id.is_string() || id.is_i64() || id.is_u64()) {
        return Some(failure(&Value::Null, -32600, "invalid request"));
    }
    let params = &input["params"];
    let result = match input["method"].as_str()? {
        "ping" => json!({}),
        "initialize" | "server/discover" => {
            let mut capabilities = json!({"capabilities":{"tools":{}},"serverInfo":{"name":"comitia","version":env!("CARGO_PKG_VERSION")}});
            if input["method"] == "initialize" {
                if params["protocolVersion"].as_str().is_none_or(str::is_empty) {
                    return Some(failure(id, -32602, "invalid params"));
                }
                capabilities["protocolVersion"] = json!(PROTOCOL);
            } else {
                capabilities["supportedVersions"] = json!([PROTOCOL]);
            }
            capabilities
        }
        "tools/list" => json!({"tools":TOOLS.iter().map(Tool::describe).collect::<Vec<_>>()}),
        "tools/call" => {
            let Some(tool) = TOOLS.iter().find(|t| t.name == params["name"]) else {
                return Some(failure(id, -32602, "unknown tool"));
            };
            let args = params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));
            let compact = args["compact"] == true;
            match tool.call(remote, args, defaults).await {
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
    Some(json!({"jsonrpc":"2.0","id":id,"result":result}))
}

pub(super) async fn run(
    remote: &Remote<'_>,
    mut input: impl AsyncBufRead + Unpin,
    mut output: impl AsyncWrite + Unpin,
    defaults: Option<Value>,
) -> io::Result<()> {
    let mut line = Vec::new();
    loop {
        line.clear();
        let size = (&mut input)
            .take((wire::MAX_BODY + 1) as u64)
            .read_until(b'\n', &mut line)
            .await?;
        if size == 0 {
            return Ok(());
        }
        let reply = if size > wire::MAX_BODY {
            while !line.ends_with(b"\n") {
                line.clear();
                if (&mut input)
                    .take(wire::MAX_BODY as u64)
                    .read_until(b'\n', &mut line)
                    .await?
                    == 0
                {
                    break;
                }
            }
            Some(failure(&Value::Null, -32600, "frame too large"))
        } else {
            frame(remote, &line, defaults.as_ref()).await
        };
        if let Some(response) = reply {
            let mut encoded = response.to_string();
            encoded.push('\n');
            output.write_all(encoded.as_bytes()).await?;
            output.flush().await?;
        }
    }
}

pub async fn mcp(server_url: &str, token: &str) -> Result<(), &'static str> {
    let remote = Remote::new(server_url, token).map_err(|_| "invalid MCP server or credential")?;
    let defaults=std::env::var("COMITIA_AGENT_INSTANCE").ok().filter(|v|!v.is_empty()).map(|id|{
        json!({"id":id,"label":std::env::var("COMITIA_AGENT_INSTANCE_LABEL").unwrap_or_default()})
    });
    run(
        &remote,
        BufReader::new(tokio::io::stdin()),
        tokio::io::stdout(),
        defaults,
    )
    .await
    .map_err(|_| "MCP stream failed")
}
