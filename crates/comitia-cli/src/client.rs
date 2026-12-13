//! Typed command adapters. All policy decisions belong to the service.
use clap::{Args, Subcommand};
use comitia_service::{Error, now, timestamp};
use serde::Serialize;
use serde_json::{Value, json};
use std::path::PathBuf;
mod messages;
mod tasks;
use messages::{Replay, Send, Watch};
use tasks::{Claim, Finish, Outcome, Recover, Renew, TaskList};

pub fn duration(raw: &str) -> Result<i64, &'static str> {
    let bad = "expected a positive whole number of seconds or duration";
    let mut rest = raw;
    let mut seconds = 0i64;
    while !rest.is_empty() {
        let n = rest.bytes().take_while(u8::is_ascii_digit).count();
        let value = rest[..n].parse::<i64>().map_err(|_| bad)?;
        let (scale, tail) = match rest.as_bytes().get(n) {
            None if rest == raw => (1, ""),
            Some(b's') => (1, &rest[n + 1..]),
            Some(b'm') => (60, &rest[n + 1..]),
            Some(b'h') => (3600, &rest[n + 1..]),
            _ => return Err(bad),
        };
        seconds = seconds
            .checked_add(value.checked_mul(scale).ok_or(bad)?)
            .ok_or(bad)?;
        rest = tail;
    }
    (1..=9_223_372_036)
        .contains(&seconds)
        .then_some(seconds)
        .ok_or(bad)
}

pub fn permissions(raw: &str) -> Result<i64, &'static str> {
    raw.split(',').try_fold(0, |bits, name| {
        Ok(bits
            | match name.trim() {
                "read" => 1,
                "write" => 2,
                "claim" => 4,
                "grant" => 8,
                "admin" => 16,
                "create" => 32,
                "all" => 63,
                _ => return Err("invalid permissions"),
            })
    })
}

#[derive(Subcommand)]
pub enum Client {
    /// Read negotiated server capabilities.
    ServerInfo,
    /// Check writer admission and process-local counters as an administrator.
    StorageStatus,
    /// Create a workspace as an administrator.
    WorkspaceCreate {
        #[arg(long)]
        name: String,
    },
    /// Create a top-level or child context.
    ContextCreate {
        #[arg(long)]
        name: String,
        #[arg(
            long,
            required_unless_present = "parent_id",
            conflicts_with = "parent_id"
        )]
        workspace_id: Option<String>,
        #[arg(long)]
        parent_id: Option<String>,
        #[arg(long, requires = "parent_id")]
        task_id: Option<String>,
        #[arg(long, requires = "parent_id")]
        parent_readable: bool,
    },
    /// List visible conversations.
    ContextList(After),
    /// Get conversation metadata.
    ContextGet(Context),
    /// List immediate children.
    ContextChildren {
        #[arg(long)]
        parent_id: String,
        #[command(flatten)]
        page: After,
    },
    /// Make a conversation read only.
    ContextArchive(Context),
    /// Inspect my role or a session's role as an administrator.
    ContextAccess {
        #[command(flatten)]
        context: Context,
        #[arg(long, default_value = "")]
        session_id: String,
    },
    /// Assign observer or facilitator access as an administrator.
    ContextAssign {
        #[command(flatten)]
        context: Context,
        #[arg(
            long,
            required_unless_present = "session_id",
            conflicts_with = "session_id"
        )]
        name: Option<String>,
        #[arg(long)]
        session_id: Option<String>,
        #[arg(long, requires = "name")]
        federated_only: bool,
        #[arg(long,value_parser=["observer","facilitator"])]
        role: String,
        #[arg(long,alias="ttl-seconds",value_parser=duration,default_value="1h")]
        ttl: i64,
    },
    /// Create a scoped child session. Protect its output as a credential.
    Delegate(Delegate),
    /// Revoke a session and all its descendants.
    Revoke {
        #[arg(long)]
        session_id: String,
    },
    /// Grant permissions to an existing session.
    Grant {
        #[arg(long)]
        session_id: String,
        #[arg(long)]
        context_id: String,
        #[arg(long,value_parser=permissions,default_value="read")]
        permissions: i64,
        #[arg(long,value_parser=duration,default_value="1h")]
        ttl: i64,
    },
    /// Revoke a grant.
    GrantRevoke {
        #[arg(long)]
        grant_id: String,
    },
    /// Add an external reference.
    ReferenceAdd {
        #[arg(long)]
        context_id: String,
        #[arg(long)]
        kind: String,
        #[arg(long)]
        uri: String,
    },
    /// List external references.
    ReferenceList {
        #[command(flatten)]
        context: Context,
        #[command(flatten)]
        page: After,
    },
    /// List sessions with direct read access.
    Participants(Page),
    /// List recorded agent activity.
    Instances(Page),
    /// Store resume metadata visible to all readers. Never include secrets.
    InstanceResume {
        #[command(flatten)]
        context: Context,
        #[command(flatten)]
        instance: Instance,
        #[arg(long)]
        resume_file: PathBuf,
    },
    /// Append a message with a stable deduplication key.
    Send(Send),
    /// Read one message from a conversation.
    MessageGet {
        #[arg(long)]
        context_id: String,
        #[arg(long)]
        message_id: String,
    },
    /// Read messages after a sequence.
    Replay(Replay),
    /// Wait for matching messages.
    Wait {
        #[command(flatten)]
        replay: Replay,
        #[arg(long, default_value_t = 30.)]
        timeout_seconds: f64,
    },
    /// Stream messages from the saved acknowledgement cursor.
    Watch(Watch),
    /// Advance the acknowledgement cursor.
    Ack {
        #[command(flatten)]
        context: Context,
        #[arg(long)]
        sequence: i64,
        #[arg(long)]
        agent_instance: Option<String>,
    },
    /// Inspect the acknowledgement cursor.
    Cursor {
        #[command(flatten)]
        context: Context,
        #[arg(long)]
        agent_instance: Option<String>,
    },
    /// Create work in a conversation.
    TaskCreate {
        #[arg(long)]
        context_id: String,
        #[arg(long)]
        title: String,
        #[arg(long, default_value = "")]
        body: String,
        #[arg(long, default_value = "")]
        operation_id: String,
    },
    /// Read a task.
    TaskGet {
        #[arg(long)]
        task_id: String,
    },
    /// List tasks by status or owner.
    TaskList(TaskList),
    /// Acquire a lease and print its private claim token.
    TaskClaim(Claim),
    /// Rotate a lost token for your current lease.
    TaskRecover(Recover),
    /// Extend a lease.
    TaskRenew(Renew),
    /// Complete a claimed task.
    TaskComplete(Finish),
    /// Return a leased task to pending.
    TaskRelease(Finish),
    /// Record a permanent failure.
    TaskFail(Outcome),
    /// Cancel with a live claim or context administration authority.
    TaskCancel(Outcome),
}

#[derive(Args, Serialize)]
pub struct Context {
    #[arg(long)]
    context_id: String,
}

#[derive(Args, Serialize)]
pub struct After {
    #[arg(long, default_value = "")]
    after_id: String,
    #[arg(long, default_value_t = 100)]
    limit: usize,
}

#[derive(Args, Serialize)]
pub struct Page {
    #[command(flatten)]
    #[serde(flatten)]
    context: Context,
    #[command(flatten)]
    #[serde(flatten)]
    after: After,
    #[arg(long)]
    page: bool,
}

impl Page {
    fn paged(&self) -> bool {
        self.page || !self.after.after_id.is_empty()
    }
}

#[derive(Args)]
pub struct Instance {
    #[arg(long)]
    agent_instance: Option<String>,
    #[arg(long)]
    agent_instance_label: Option<String>,
}

fn instance_id(id: Option<String>) -> String {
    id.or_else(|| std::env::var("COMITIA_AGENT_INSTANCE").ok())
        .unwrap_or_default()
}

impl Instance {
    fn value(self) -> Value {
        let explicit = self.agent_instance.is_some();
        let id = instance_id(self.agent_instance);
        let label = self
            .agent_instance_label
            .or_else(|| {
                if explicit {
                    None
                } else {
                    std::env::var("COMITIA_AGENT_INSTANCE_LABEL").ok()
                }
            })
            .unwrap_or_default();
        if !explicit && id.is_empty() && label.is_empty() {
            Value::Null
        } else {
            json!({"id":id,"label":label})
        }
    }
}

#[derive(Args)]
pub struct Delegate {
    #[arg(long, default_value = "agent")]
    name: String,
    #[arg(long,value_parser=duration,default_value="1h")]
    ttl: i64,
    #[arg(long, required_unless_present = "grant")]
    context_id: Option<String>,
    #[arg(long,value_parser=permissions)]
    permissions: Option<i64>,
    /// Lifetime of the single-context grant. Defaults to one hour or the session TTL if shorter.
    #[arg(long,value_parser=duration)]
    grant_ttl: Option<i64>,
    /// Repeat CONTEXT_ID:PERMISSIONS:TTL for an atomic multi-context delegation.
    #[arg(long,conflicts_with_all=["context_id","permissions","grant_ttl"])]
    grant: Vec<String>,
}

fn expires(seconds: i64) -> String {
    timestamp(now() + chrono::Duration::seconds(seconds))
}

impl Delegate {
    fn body(self) -> Result<Value, Error> {
        let grant = |cid: &str, permissions: i64, ttl: i64| {
            if cid.is_empty() || ttl > self.ttl {
                return Err(Error::Invalid);
            }
            Ok(json!({"context_id":cid,"permissions":permissions,"expires_at":expires(ttl)}))
        };
        let mut grants = Vec::new();
        if let Some(cid) = self.context_id {
            grants.push(grant(
                &cid,
                self.permissions.unwrap_or(7),
                self.grant_ttl.unwrap_or(self.ttl.min(3600)),
            )?);
        } else {
            for item in self.grant {
                let (cid, tail) = item.split_once(':').ok_or(Error::Invalid)?;
                let (p, t) = tail.split_once(':').ok_or(Error::Invalid)?;
                grants.push(grant(
                    cid,
                    permissions(p).map_err(|_| Error::Invalid)?,
                    duration(t).map_err(|_| Error::Invalid)?,
                )?);
            }
        }
        Ok(json!({"delegate":{"principal_name":self.name,"ttl_seconds":self.ttl,"grants":grants}}))
    }
}

pub struct Request(pub &'static str, pub Value, pub &'static str);

impl Client {
    pub fn request(self) -> Result<Request, Error> {
        use Client::*;
        Ok(match self {
            StorageStatus => Request("storage_status", json!({}), "storage_status"),
            ServerInfo => Request("server_info", json!({}), "server_info"),
            WorkspaceCreate { name } => {
                Request("workspaces/create", json!({"name":name}), "workspace")
            }
            ContextCreate {
                name,
                workspace_id,
                parent_id,
                task_id,
                parent_readable,
            } => match parent_id {
                Some(parent) => Request(
                    "contexts/create-child",
                    json!({"child_context":{"parent_context_id":parent,"name":name,"task_id":task_id.unwrap_or_default(),"parent_readable":parent_readable}}),
                    "context",
                ),
                None => Request(
                    "contexts/create",
                    json!({"create_context":{"workspace_id":workspace_id,"name":name}}),
                    "context",
                ),
            },
            ContextList(p) => Request("contexts/list", json!(p), "contexts"),
            ContextGet(c) => Request("contexts/get", json!(c), "context"),
            ContextChildren { parent_id, page } => Request(
                "contexts/children",
                json!({"context_id":parent_id,"after_id":page.after_id,"limit":page.limit}),
                "contexts",
            ),
            ContextArchive(c) => Request("contexts/archive", json!(c), "archived"),
            ContextAccess {
                context,
                session_id,
            } => Request(
                "contexts/access",
                json!({"context_id":context.context_id,"session_id":session_id}),
                "",
            ),
            ContextAssign {
                context,
                name,
                session_id,
                federated_only,
                role,
                ttl,
            } => Request(
                "contexts/assign",
                json!({"context_id":context.context_id,"name":name.unwrap_or_default(),"session_id":session_id.unwrap_or_default(),"role":role,"ttl_seconds":ttl,"federated_only":federated_only}),
                "",
            ),
            Delegate(d) => Request("sessions/delegate", d.body()?, ""),
            Revoke { session_id } => {
                Request("sessions/revoke", json!({"session_id":session_id}), "ok")
            }
            Grant {
                session_id,
                context_id,
                permissions,
                ttl,
            } => Request(
                "grants/create",
                json!({"grant":{"session_id":session_id,"context_id":context_id,"permissions":permissions,"expires_at":expires(ttl)}}),
                "grant",
            ),
            GrantRevoke { grant_id } => {
                Request("grants/revoke", json!({"grant_id":grant_id}), "ok")
            }
            ReferenceAdd {
                context_id,
                kind,
                uri,
            } => Request(
                "references/add",
                json!({"reference":{"context_id":context_id,"kind":kind,"uri":uri}}),
                "reference",
            ),
            ReferenceList { context, page } => Request(
                "references/list",
                json!({"context_id":context.context_id,"after_id":page.after_id,"limit":page.limit}),
                "reference_page",
            ),
            Participants(p) => Request(
                "participants/list",
                json!(p),
                if p.paged() {
                    "participant_page"
                } else {
                    "participants"
                },
            ),
            Instances(p) => Request(
                "instances/list",
                json!(p),
                if p.paged() {
                    "instance_page"
                } else {
                    "instances"
                },
            ),
            InstanceResume {
                context,
                instance,
                resume_file,
            } => Request(
                "instances/resume",
                json!({"context_id":context.context_id,"agent_instance":instance.value(),"resume":messages::file_json(&resume_file,4096)?}),
                "ok",
            ),
            Send(s) => s.request()?,
            MessageGet {
                context_id,
                message_id,
            } => Request(
                "messages/get",
                json!({"context_id":context_id,"message_id":message_id}),
                "message",
            ),
            Replay(r) => r.request(None)?,
            Wait {
                replay,
                timeout_seconds,
            } => replay.request(Some(timeout_seconds))?,
            Watch(_) => return Err(Error::Invalid),
            Ack {
                context,
                sequence,
                agent_instance,
            } => Request(
                "messages/ack",
                json!({"context_id":context.context_id,"after":sequence,"agent_instance":instance_id(agent_instance)}),
                "ok",
            ),
            Cursor {
                context,
                agent_instance,
            } => Request(
                "messages/cursor",
                json!({"context_id":context.context_id,"agent_instance":instance_id(agent_instance)}),
                "cursor",
            ),
            TaskCreate {
                context_id,
                title,
                body,
                operation_id,
            } => Request(
                "tasks/create",
                json!({"context_id":context_id,"task":{"title":title,"body":body,"operation_id":operation_id}}),
                "task",
            ),
            TaskGet { task_id } => Request("tasks/get", json!({"task_id":task_id}), "task"),
            TaskList(t) => t.request(),
            TaskClaim(t) => t.request(),
            TaskRecover(t) => t.request(),
            TaskRenew(t) => t.request()?,
            TaskComplete(t) => Request("tasks/complete", t.value()?, "task"),
            TaskRelease(t) => Request("tasks/release", t.value()?, "task"),
            TaskFail(t) => Request("tasks/fail", t.value()?, "task"),
            TaskCancel(t) => Request("tasks/cancel", t.value()?, "task"),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounded_seconds_and_explicit_permissions() {
        assert_eq!(duration("1h30m15s"), Ok(5415));
        assert_eq!(duration("60"), Ok(60));
        for value in [
            "",
            "0",
            "0s",
            "-1h",
            "10ms",
            "1h30",
            "18446744073709551615h",
            "9999999999",
        ] {
            assert!(duration(value).is_err());
        }
        assert_eq!(permissions("read, write,read"), Ok(3));
        assert_eq!(permissions("all"), Ok(63));
        for invalid in ["read,", "owner", "guidance"] {
            assert!(permissions(invalid).is_err());
        }
    }
}
