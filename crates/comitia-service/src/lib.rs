//! All adapters enter through Service::call. Authorization and mutation share
//! one database transaction. A wait rechecks access with each new snapshot.
mod auth;
mod ops;
mod presence;
mod records;
pub mod review;
mod status;
mod wait;
pub use comitia_storage::{Db, Error, Result, Row, Store, now, parse_time, timestamp};
use rand::{RngCore, rngs::OsRng};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::time::Duration;

fn decode<T: DeserializeOwned>(v: Value) -> Result<T> {
    serde_json::from_value(v).map_err(|_| Error::Invalid)
}
fn id() -> String {
    format!("{:016x}{:016x}", OsRng.next_u64(), OsRng.next_u64())
}
fn token() -> String {
    format!("ct_{}{}", id(), id())
}
fn hash(raw: &str) -> String {
    format!("{:x}", Sha256::digest(raw.as_bytes()))
}

#[derive(Clone)]
pub struct Service(
    Store,
    Option<std::sync::Arc<comitia_identity::Verifier>>,
    std::sync::Arc<std::sync::Mutex<status::Writes>>,
    std::sync::Arc<comitia_storage::Changes>,
);
impl Service {
    pub fn new(store: Store) -> Self {
        Self(store, None, Default::default(), Default::default())
    }

    pub fn with_identity(mut self, verifier: comitia_identity::Verifier) -> Self {
        self.1 = Some(std::sync::Arc::new(verifier));
        self
    }

    pub fn identity(&self) -> Option<&comitia_identity::Verifier> {
        self.1.as_deref()
    }

    pub async fn ready(&self) -> bool {
        matches!(
            tokio::time::timeout(Duration::from_secs(2), async {
                self.0
                    .begin(false)
                    .await?
                    .one("SELECT id FROM principals LIMIT 1", &[])
                    .await
            })
            .await,
            Ok(Ok(_))
        )
    }

    /// Only available from the offline CLI, with exclusive database access.
    pub async fn bootstrap(&self, name: &str, ttl_seconds: i64) -> Result<Value> {
        let name = name.trim();
        if name.is_empty()
            || name.len() > 128
            || name.chars().any(char::is_control)
            || !(1..=31_536_000).contains(&ttl_seconds)
        {
            return Err(Error::Invalid);
        }
        let mut db = self.0.begin(true).await?;
        if db
            .one("SELECT 1 FROM principals LIMIT 1", &[])
            .await?
            .is_some()
        {
            return Err(Error::Conflict);
        }
        let pid = id();
        let sid = id();
        let secret = token();
        let at = timestamp(db.now);
        let expiry = timestamp(db.now + chrono::Duration::seconds(ttl_seconds));
        db.exec(
            "INSERT INTO principals(id,name,admin,created_at) VALUES($1,$2,TRUE,ts($3))",
            &[&pid, name, &at],
        )
        .await?;
        db.exec("INSERT INTO sessions(id,principal_id,token_hash,expires_at,created_at) VALUES($1,$2,$3,ts($4),ts($5))",&[&sid,&pid,&hash(&secret),&expiry,&at]).await?;
        records::audit(&mut db, &sid, "bootstrap", "", "", false).await?;
        db.commit().await?;
        Ok(
            json!({"principal":{"ID":pid,"Name":name,"Admin":true,"CreatedAt":at},
            "credential":{"Session":{"ID":sid,"PrincipalID":pid,"CreatedAt":at,"ExpiresAt":expiry},"Token":secret}}),
        )
    }

    /// Only the offline operator CLI can request recovery. Existing sessions
    /// and grants are never reactivated or copied onto the recovery session.
    pub async fn recover_admin(&self, principal_id: &str) -> Result<Value> {
        let mut db = self.0.begin(true).await?;
        if db.is_postgres()
            && db
                .one(
                    "SELECT 1 FROM pg_catalog.pg_namespace WHERE nspname='comitia'
             AND pg_catalog.pg_get_userbyid(nspowner)=current_user",
                    &[],
                )
                .await?
                .is_none()
        {
            return Err(Error::Forbidden);
        }
        let result = auth::recover(&mut db, principal_id).await?;
        let sid = result["credential"]["session"]["id"]
            .as_str()
            .ok_or(Error::Internal)?;
        records::audit(&mut db, sid, "recover-admin", "", principal_id, false).await?;
        db.commit().await?;
        Ok(result)
    }

    async fn native_actor(&self, db: &mut Db, raw: &str) -> Result<auth::Actor> {
        let actor = auth::authenticate(db, raw).await?;
        if self
            .1
            .as_ref()
            .is_some_and(|policy| policy.is_bound(&actor.sid))
        {
            return Err(Error::Unauthenticated);
        }
        Ok(actor)
    }

    /// Validate local installer credentials without exposing grant contents.
    pub async fn check_permissions(&self, raw: &str, cid: &str, permission: i64) -> Result<()> {
        if raw.is_empty() || raw.len() > 4096 || permission <= 0 || permission & !63 != 0 {
            return Err(Error::Invalid);
        }
        let mut db = self.0.begin(false).await?;
        let actor = self.native_actor(&mut db, raw).await?;
        auth::require(&mut db, &actor, cid, permission).await?;
        db.commit().await
    }

    pub async fn call(&self, raw: &str, route: &str, body: Value) -> Result<Value> {
        if !body.is_object() {
            return Err(Error::Invalid);
        }
        match route {
            "contexts/changes" | "messages/wait" => self.wait(raw, route, body).await,
            _ => self.once(raw, route, body).await,
        }
    }

    async fn once(&self, raw: &str, route: &str, body: Value) -> Result<Value> {
        if raw.is_empty() || raw.len() > 4096 {
            return Err(Error::Unauthenticated);
        }
        let write = !matches!(
            route,
            "messages/schemas/list"
                | "messages/schemas/get"
                | "contexts/list"
                | "contexts/get"
                | "contexts/changes"
                | "contexts/access"
                | "contexts/children"
                | "messages/get"
                | "messages/cursor"
                | "messages/replay"
                | "tasks/get"
                | "tasks/list"
                | "participants/list"
                | "instances/list"
                | "users/list"
                | "agents/list"
                | "agents/pending"
                | "audit/list"
                | "references/list"
                | "server_info"
                | "storage_status"
        );
        let started = std::time::Instant::now();
        let result = self.transaction(raw, route, body, write).await;
        if write && let Ok(mut stats) = self.2.lock() {
            stats.record(
                started.elapsed().as_millis() as u64,
                result.as_ref().map(|_| ()).map_err(|e| *e),
                false,
                false,
            );
        }
        result
    }

    async fn transaction(&self, raw: &str, route: &str, body: Value, write: bool) -> Result<Value> {
        if matches!(route, "agents/sync" | "agents/pending") {
            let policy = self.identity().ok_or(Error::Unauthenticated)?;
            let mut db = self.0.begin(write).await?;
            let result = auth::agents::provision(&mut db, raw, route, body, policy).await?;
            db.commit().await?;
            return Ok(result);
        }
        let external = if raw.starts_with("ct_") {
            None
        } else {
            Some(
                self.1
                    .as_ref()
                    .ok_or(Error::Unauthenticated)?
                    .verify_request(raw)
                    .await
                    .ok_or(Error::Unauthenticated)?,
            )
        };
        let mut db = self.0.begin(write).await?;
        let federated = external.is_some();
        let a = match external {
            Some(identity) => {
                let actor = match auth::directory::login(&mut db, &identity, write).await? {
                    Some(actor) => actor,
                    None => {
                        drop(db);
                        db = self.0.begin(true).await?;
                        auth::directory::login(&mut db, &identity, true)
                            .await?
                            .ok_or(Error::Unauthenticated)?
                    }
                };
                // Never let an expiring external login mint durable delegated credentials.
                if route.starts_with("sessions/") || route.starts_with("grants/") {
                    return Err(Error::Forbidden);
                }
                actor
            }
            None => self.native_actor(&mut db, raw).await?,
        };
        let cid = body["context_id"]
            .as_str()
            .or_else(|| body["reference"]["context_id"].as_str())
            .unwrap_or_default()
            .to_owned();
        let subject = ["task_id", "grant_id", "session_id"]
            .into_iter()
            .find_map(|k| body[k].as_str())
            .unwrap_or_default()
            .to_owned();
        let audit_route = if route == "agents/update" {
            format!("agents/{}", body["action"].as_str().ok_or(Error::Invalid)?)
        } else {
            route.to_owned()
        };
        let response = match route {
            "agents/create" | "agents/update" | "agents/list" => {
                auth::agents::manage(&mut db, &a, route, body, self.identity()).await?
            }
            "storage_status" => {
                if !a.admin {
                    return Err(Error::Forbidden);
                }
                if body != json!({}) {
                    return Err(Error::Invalid);
                }
                db.commit().await?;
                return self.storage_status(raw).await;
            }
            "server_info" => {
                if body != json!({}) {
                    return Err(Error::Invalid);
                }
                json!({"server_info":{"version":env!("CARGO_PKG_VERSION"),"protocol_version":"2025-06-18",
                    "build":{"revision":option_env!("COMITIA_BUILD_REVISION").unwrap_or("unknown"),
                            "dirty":option_env!("COMITIA_BUILD_DIRTY").unwrap_or("unknown")},"features":[
                    "agent_instances","default_agent_instance","child_contexts","context_archive","task_status","approvals",
                    "instance_claims","task_mutation_receipts","task_claim_recovery","task_result_fencing",
                    "message_schema_discovery","durable_requests","merge_certificates","wait_messages","context_changes",
                    "context_tools","grant_tools","build_provenance","replay_filters","strict_recipients",
                    "storage_status","delegated_sessions","presence","context_references","conversation_roles","federated_directory","agent_registry"
                ]}})
            }
            "contexts/changes" => ops::messages::sequence(&mut db, &a, &cid).await?,
            "instances/list" => presence::list(&mut db, &a, body).await?,
            "instances/resume" => presence::resume(&mut db, &a, body).await?,
            "audit/list" => records::list(&mut db, &a, body).await?,
            "references/list" | "references/add" => {
                records::references(&mut db, &a, route, body).await?
            }
            _ if route.starts_with("messages/") || route.starts_with("tasks/") => {
                ops::dispatch(&mut db, &a, route, body).await?
            }
            _ => auth::dispatch(&mut db, &a, route, body).await?,
        };
        let mut changed_bucket = None;
        if write {
            let cid = response["context"]["id"]
                .as_str()
                .or_else(|| response["grant"]["context_id"].as_str())
                .or_else(|| response["task"]["context_id"].as_str())
                .or_else(|| response["claim"]["task"]["context_id"].as_str())
                .unwrap_or(&cid);
            let subject = response["credential"]["session"]["id"]
                .as_str()
                .or_else(|| {
                    (route == "agents/create")
                        .then(|| response["session_id"].as_str())
                        .flatten()
                })
                .or_else(|| {
                    [
                        "grant",
                        "message",
                        "task",
                        "reference",
                        "principal",
                        "workspace",
                    ]
                    .into_iter()
                    .find_map(|k| response[k]["id"].as_str())
                })
                .unwrap_or(&subject);
            let grant_context;
            let cid = if route == "grants/revoke" {
                grant_context = db
                    .one("SELECT context_id FROM grants WHERE id=$1", &[subject])
                    .await?
                    .ok_or(Error::Internal)?
                    .text(0)?;
                &grant_context
            } else {
                cid
            };
            records::audit(&mut db, &a.sid, &audit_route, cid, subject, federated).await?;
            if route == "messages/append" || route.starts_with("tasks/") {
                changed_bucket = Some(wait::bucket(cid));
            }
            if route == "sessions/delegate" {
                for grant in response["grants"].as_array().ok_or(Error::Internal)? {
                    records::audit(
                        &mut db,
                        &a.sid,
                        route,
                        grant["context_id"].as_str().ok_or(Error::Internal)?,
                        grant["id"].as_str().ok_or(Error::Internal)?,
                        federated,
                    )
                    .await?;
                }
            }
        }
        if federated && a.expires <= now() {
            return Err(Error::Unauthenticated);
        }
        db.commit().await?;
        // Revocation can affect readers of any child conversation.
        if changed_bucket.is_some()
            || matches!(route, "sessions/revoke" | "grants/revoke" | "agents/update")
        {
            self.3.publish(&self.0, changed_bucket).await;
        }
        Ok(response)
    }
}
