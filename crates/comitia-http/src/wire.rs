//! Strict JSON decoding and the v1 record aliases. Never translate opaque
//! envelope payloads, self-reported instances, or already tagged role records.
use comitia_service::Error;
use serde::de::{self, Deserialize, Deserializer, MapAccess, SeqAccess, Visitor};
use serde_json::{Map, Value};
use std::fmt;

pub(crate) const MAX_BODY: usize = 1 << 20;
pub(crate) const WIRE: &str = "x-comitia-wire";
pub(crate) const CANONICAL: &str = "canonical";

/// A single route allowlist protects both outbound credential destinations
/// and request logs. Bootstrap is local-only.
pub(crate) fn route(name: &str) -> Option<&'static str> {
    [
        "server_info",
        "storage_status",
        "instances/list",
        "instances/resume",
        "messages/schemas/list",
        "messages/schemas/get",
        "messages/wait",
        "references/add",
        "references/list",
        "audit/list",
        "workspaces/create",
        "contexts/create",
        "contexts/create-child",
        "contexts/get",
        "contexts/changes",
        "contexts/list",
        "contexts/children",
        "contexts/access",
        "contexts/assign",
        "contexts/archive",
        "participants/list",
        "users/list",
        "agents/list",
        "agents/create",
        "agents/update",
        "agents/pending",
        "agents/sync",
        "principals/create",
        "sessions/mint",
        "sessions/delegate",
        "sessions/revoke",
        "grants/create",
        "grants/revoke",
        "messages/append",
        "messages/replay",
        "messages/get",
        "messages/cursor",
        "messages/ack",
        "tasks/create",
        "tasks/get",
        "tasks/list",
        "tasks/claim",
        "tasks/recover",
        "tasks/renew",
        "tasks/complete",
        "tasks/release",
        "tasks/fail",
        "tasks/cancel",
    ]
    .into_iter()
    .find(|&r| r == name)
}

// serde_json::Value normally replaces duplicate keys before a typed request
// can see them. Reject duplicates at every depth, including escaped aliases.
pub fn decode(body: &[u8]) -> Result<Value, Error> {
    serde_json::from_slice::<Unique>(body)
        .map(|v| v.0)
        .map_err(|_| Error::Invalid)
}

struct Unique(Value);

impl<'de> Deserialize<'de> for Unique {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        d.deserialize_any(UniqueVisitor)
    }
}

struct UniqueVisitor;
impl<'de> Visitor<'de> for UniqueVisitor {
    type Value = Unique;
    fn expecting(&self, fmt: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt.write_str("valid JSON with unique keys")
    }
    fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<Unique, M::Error> {
        let mut out = Map::new();
        while let Some(key) = map.next_key::<String>()? {
            if out.contains_key(&key) {
                return Err(de::Error::custom("duplicate key"));
            }
            out.insert(key, map.next_value::<Unique>()?.0);
        }
        Ok(Unique(Value::Object(out)))
    }
    fn visit_seq<S: SeqAccess<'de>>(self, mut seq: S) -> Result<Unique, S::Error> {
        let mut out = Vec::new();
        while let Some(item) = seq.next_element::<Unique>()? {
            out.push(item.0);
        }
        Ok(Unique(Value::Array(out)))
    }
    fn visit_unit<E>(self) -> Result<Unique, E> {
        Ok(Unique(Value::Null))
    }
    fn visit_bool<E>(self, v: bool) -> Result<Unique, E> {
        Ok(Unique(v.into()))
    }
    fn visit_str<E>(self, v: &str) -> Result<Unique, E> {
        Ok(Unique(v.into()))
    }
    fn visit_i64<E>(self, v: i64) -> Result<Unique, E> {
        Ok(Unique(v.into()))
    }
    fn visit_u64<E>(self, v: u64) -> Result<Unique, E> {
        Ok(Unique(v.into()))
    }
    fn visit_f64<E>(self, v: f64) -> Result<Unique, E> {
        Ok(Unique(v.into()))
    }
}

const FIELDS: &[(&str, &str)] = &[
    ("kind", "Kind"),
    ("uri", "URI"),
    ("id", "ID"),
    ("name", "Name"),
    ("created_at", "CreatedAt"),
    ("updated_at", "UpdatedAt"),
    ("expires_at", "ExpiresAt"),
    ("revoked_at", "RevokedAt"),
    ("admin", "Admin"),
    ("principal_id", "PrincipalID"),
    ("parent_id", "ParentID"),
    ("session_id", "SessionID"),
    ("parent_grant_id", "ParentGrantID"),
    ("issuer_session_id", "IssuerSessionID"),
    ("permissions", "Permissions"),
    ("workspace_id", "WorkspaceID"),
    ("context_id", "ContextID"),
    ("parent_context_id", "ParentContextID"),
    ("creator_session_id", "CreatorSessionID"),
    ("parent_readable", "ParentReadable"),
    ("archived", "Archived"),
    ("archived_at", "ArchivedAt"),
    ("task_id", "TaskID"),
    ("title", "Title"),
    ("status", "Status"),
    ("body", "Body"),
    ("lease_owner_session_id", "LeaseOwnerSessionID"),
    ("lease_version", "LeaseVersion"),
    ("lease_expires_at", "LeaseExpiresAt"),
    ("dedupe_key", "DedupeKey"),
    ("sequence", "Sequence"),
    ("task", "Task"),
    ("session", "Session"),
    ("token", "Token"),
];

fn alias(map: &mut Map<String, Value>, old: &str, new: &str) -> Result<(), Error> {
    if let Some(value) = map.remove(old)
        && map.insert(new.into(), value).is_some()
    {
        return Err(Error::Invalid);
    }
    Ok(())
}

fn seconds(map: &mut Map<String, Value>, name: &str) -> Result<(), Error> {
    if let Some(ttl) = map.remove("ttl") {
        let ns = ttl.as_i64().ok_or(Error::Invalid)?;
        if ns % 1_000_000_000 != 0
            || map
                .insert(name.into(), (ns / 1_000_000_000).into())
                .is_some()
        {
            return Err(Error::Invalid);
        }
    }
    Ok(())
}

pub(crate) fn request(route: &str, mut input: Value) -> Result<Value, Error> {
    let map = input.as_object_mut().ok_or(Error::Invalid)?;
    let nested = match route {
        "contexts/create" => "create_context",
        "references/add" => "reference",
        "contexts/create-child" => "child_context",
        "grants/create" => "grant",
        "sessions/delegate" => "delegate",
        "tasks/create" => "task",
        "messages/append" => "message",
        "tasks/claim" | "tasks/renew" => {
            seconds(map, "lease_seconds")?;
            return Ok(input);
        }
        "sessions/mint" => {
            seconds(map, "ttl_seconds")?;
            return Ok(input);
        }
        _ => return Ok(input),
    };
    let record = map
        .get_mut(nested)
        .and_then(Value::as_object_mut)
        .ok_or(Error::Invalid)?;
    for &(canonical, legacy) in FIELDS {
        alias(record, legacy, canonical)?;
    }
    if nested == "delegate" {
        alias(record, "PrincipalName", "principal_name")?;
        alias(record, "TTL", "ttl")?;
        seconds(record, "ttl_seconds")?;
        alias(record, "Grants", "grants")?;
        if let Some(grants) = record.get_mut("grants").and_then(Value::as_array_mut) {
            for grant in grants {
                let grant = grant.as_object_mut().ok_or(Error::Invalid)?;
                for &(canonical, legacy) in FIELDS {
                    alias(grant, legacy, canonical)?;
                }
            }
        }
    }
    Ok(input)
}

fn record(value: &mut Value, canonical: bool) -> Result<(), Error> {
    if let Some(items) = value.as_array_mut() {
        for item in items {
            record(item, canonical)?;
        }
    } else if let Some(map) = value.as_object_mut() {
        for key in ["task", "Task", "session", "Session"] {
            if let Some(inner) = map.get_mut(key) {
                record(inner, canonical)?;
            }
        }
        for &(snake, legacy) in FIELDS {
            if canonical {
                alias(map, legacy, snake)?;
            } else {
                alias(map, snake, legacy)?;
            }
        }
    }
    Ok(())
}

pub(crate) fn translate(route: &str, mut input: Value, canonical: bool) -> Result<Value, Error> {
    if matches!(route, "contexts/access" | "contexts/assign") {
        return Ok(input);
    }
    let map = input.as_object_mut().ok_or(Error::Internal)?;
    for key in [
        "reference",
        "workspace",
        "context",
        "contexts",
        "message",
        "messages",
        "participant",
        "participants",
        "task",
        "tasks",
        "claim",
        "session",
        "principal",
        "credential",
        "grant",
        "grants",
    ] {
        if let Some(value) = map.get_mut(key) {
            record(value, canonical)?;
        }
    }
    for (page, list) in [
        ("reference_page", "references"),
        ("page", "messages"),
        ("task_page", "tasks"),
        ("participant_page", "participants"),
    ] {
        if let Some(value) = map.get_mut(page).and_then(|v| v.get_mut(list)) {
            record(value, canonical)?;
        }
    }
    Ok(input)
}
