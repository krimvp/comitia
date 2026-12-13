//! Message and task commands. The caller holds one authorized snapshot or
//! serialized write transaction until the entire operation has succeeded.
use crate::{
    Db, Error, Result, Row,
    auth::{Actor, addressable, has_direct, require},
    decode, hash, id, parse_time, timestamp, token,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub(crate) mod messages;
mod tasks;

const READ: i64 = 1;
const WRITE: i64 = 2;
const CLAIM: i64 = 4;
const ADMIN: i64 = 16;
const GUIDANCE: i64 = 1 << 30;
const TASK_EVENT: &str = "comitia.task-event.v1";
const DISCUSSION: &str = "comitia.discussion.v1";
const BODY_LIMIT: usize = 1 << 20;
const DEFAULT_LIMIT: usize = 100;

#[derive(Clone, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Instance {
    id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    label: String,
}

fn valid_id(id: &str) -> bool {
    (1..=64).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

fn validate_instance(instance: Option<&Instance>) -> Result<()> {
    if let Some(i) = instance
        && (!valid_id(&i.id) || i.label.len() > 128 || i.label.chars().any(char::is_control))
    {
        return Err(Error::Invalid);
    }
    Ok(())
}

fn from_instance(id: String, label: String) -> Option<Instance> {
    (!id.is_empty()).then_some(Instance { id, label })
}

fn instance_fields(instance: Option<&Instance>) -> (&str, &str) {
    instance.map_or(("", ""), |i| (&i.id, &i.label))
}

fn default_limit() -> usize {
    DEFAULT_LIMIT
}

fn read_json<T: serde::de::DeserializeOwned>(value: String) -> Result<T> {
    serde_json::from_str(&value).map_err(|_| Error::Internal)
}

fn encode(value: &impl Serialize) -> Result<String> {
    serde_json::to_string(value).map_err(|_| Error::Internal)
}

pub async fn dispatch(db: &mut Db, a: &Actor, route: &str, body: Value) -> Result<Value> {
    match route {
        "messages/append" => messages::append(db, a, decode(body)?).await,
        "messages/get" => messages::get(db, a, decode(body)?).await,
        "messages/schemas/list" | "messages/schemas/get" => messages::discover(route, body),
        "messages/replay" => messages::replay(db, a, decode(body)?).await,
        "messages/cursor" => messages::cursor(db, a, decode(body)?).await,
        "messages/ack" => messages::ack(db, a, decode(body)?).await,
        "tasks/create" => tasks::create(db, a, decode(body)?).await,
        "tasks/get" => tasks::get(db, a, decode(body)?).await,
        "tasks/list" => tasks::list(db, a, decode(body)?).await,
        "tasks/claim" | "tasks/renew" | "tasks/recover" | "tasks/complete" | "tasks/release"
        | "tasks/cancel" | "tasks/fail" => tasks::transition(db, a, route, body).await,
        _ => Err(Error::NotFound),
    }
}

#[cfg(test)]
mod tests;
