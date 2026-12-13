//! All adapters enter through Service::call. Authorization and mutation share
//! one database transaction. A wait starts a new read on every poll.
mod auth;
mod ops;
mod records;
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
pub struct Service(Store);
impl Service {
    pub fn new(store: Store) -> Self {
        Self(store)
    }

    pub async fn ready(&self) -> bool {
        matches!(
            tokio::time::timeout(Duration::from_secs(2), self.0.begin(false)).await,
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
        records::audit(&mut db, &sid, "bootstrap", "", "").await?;
        db.commit().await?;
        Ok(
            json!({"principal":{"ID":pid,"Name":name,"Admin":true,"CreatedAt":at},
            "credential":{"Session":{"ID":sid,"PrincipalID":pid,"CreatedAt":at,"ExpiresAt":expiry},"Token":secret}}),
        )
    }

    pub async fn call(&self, raw: &str, route: &str, mut body: Value) -> Result<Value> {
        if !body.is_object() {
            return Err(Error::Invalid);
        }
        if route != "messages/wait" {
            return self.once(raw, route, body).await;
        }
        let timeout = match body.as_object_mut().unwrap().remove("timeout_seconds") {
            Some(t) => t.as_f64().filter(|v| *v >= 0.0).ok_or(Error::Invalid)?,
            None => 30.,
        };
        let until = tokio::time::Instant::now() + Duration::from_secs_f64(timeout.min(60.0));
        loop {
            let response = self.once(raw, "messages/replay", body.clone()).await?;
            if !response["messages"]
                .as_array()
                .or_else(|| response["page"]["messages"].as_array())
                .is_some_and(Vec::is_empty)
                || tokio::time::Instant::now() >= until
            {
                return Ok(response);
            }
            tokio::time::sleep_until(
                until.min(tokio::time::Instant::now() + Duration::from_millis(250)),
            )
            .await;
        }
    }

    async fn once(&self, raw: &str, route: &str, body: Value) -> Result<Value> {
        if raw.is_empty() || raw.len() > 1024 {
            return Err(Error::Unauthenticated);
        }
        let write = !matches!(
            route,
            "contexts/list"
                | "contexts/get"
                | "contexts/access"
                | "contexts/children"
                | "messages/get"
                | "messages/cursor"
                | "messages/replay"
                | "tasks/get"
                | "tasks/list"
                | "participants/list"
                | "audit/list"
                | "references/list"
                | "server_info"
        );
        let mut db = self.0.begin(write).await?;
        let a = auth::authenticate(&mut db, raw).await?;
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
        let response = match route {
            "server_info" => {
                if body != json!({}) {
                    return Err(Error::Invalid);
                }
                json!({"server_info":{"version":env!("CARGO_PKG_VERSION"),"protocol_version":"2025-06-18","features":["agent_instances","task_status","wait_messages"]}})
            }
            "audit/list" => records::list(&mut db, &a, body).await?,
            "references/list" | "references/add" => {
                records::references(&mut db, &a, route, body).await?
            }
            _ if route.starts_with("messages/") || route.starts_with("tasks/") => {
                ops::dispatch(&mut db, &a, route, body).await?
            }
            _ => auth::dispatch(&mut db, &a, route, body).await?,
        };
        if write {
            let cid = response["context"]["id"]
                .as_str()
                .or_else(|| response["task"]["context_id"].as_str())
                .or_else(|| response["claim"]["task"]["context_id"].as_str())
                .unwrap_or(&cid);
            let subject = ["grant", "message", "task", "reference", "principal"]
                .into_iter()
                .find_map(|k| response[k]["id"].as_str())
                .unwrap_or(&subject);
            records::audit(&mut db, &a.sid, route, cid, subject).await?;
        }
        db.commit().await?;
        Ok(response)
    }
}
