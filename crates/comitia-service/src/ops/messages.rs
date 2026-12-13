use super::*;
use comitia_storage::AssertSqlSafe;

mod protocol;
#[cfg(test)]
mod tests;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Append {
    context_id: String,
    message: Note,
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct Note {
    dedupe_key: String,
    #[serde(default)]
    body: String,
    envelope: Option<Envelope>,
    #[serde(default)]
    recipient_session_ids: Vec<String>,
    #[serde(default)]
    recipient_instances: Vec<String>,
    agent_instance: Option<Instance>,
    task_fence: Option<Fence>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Fence {
    task_id: String,
    claim_token: String,
    lease_version: i64,
}

#[derive(Clone, Deserialize, Serialize, PartialEq)]
struct Envelope {
    // Preserve imported extension fields on read. New writes are stricter.
    #[serde(flatten)]
    extensions: std::collections::BTreeMap<String, Value>,
    schema: String,
    payload: Value,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    task_id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    reply_to: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    recipient_session_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    recipient_instances: Vec<String>,
}

impl Envelope {
    fn new(schema: &str, task_id: String, payload: Value) -> Self {
        Self {
            extensions: Default::default(),
            schema: schema.to_owned(),
            payload,
            task_id,
            reply_to: String::new(),
            recipient_session_ids: vec![],
            recipient_instances: vec![],
        }
    }
}

fn recipients(target: &mut Vec<String>, extra: Vec<String>, instances: bool) -> Result<()> {
    if !extra.is_empty() {
        if !target.is_empty() {
            return Err(Error::Invalid);
        }
        *target = extra;
    }
    if target.len() > 64
        || target
            .iter()
            .any(|id| id.is_empty() || (instances && !valid_id(id)))
    {
        return Err(Error::Invalid);
    }
    target.sort_unstable();
    if target.windows(2).any(|p| p[0] == p[1]) {
        return Err(Error::Invalid);
    }
    Ok(())
}

impl Note {
    fn normalize(&mut self) -> Result<()> {
        if !(1..=256).contains(&self.dedupe_key.len())
            || (self.body.is_empty() && self.envelope.is_none())
            || self.body.len() > BODY_LIMIT
        {
            return Err(Error::Invalid);
        }
        validate_instance(self.agent_instance.as_ref())?;
        if self.envelope.is_some()
            || !self.recipient_instances.is_empty()
            || !self.recipient_session_ids.is_empty()
        {
            let env = self
                .envelope
                .get_or_insert_with(|| Envelope::new(DISCUSSION, String::new(), json!({})));
            if !env.extensions.is_empty() {
                return Err(Error::Invalid);
            }
            protocol::validate(env, &self.body)?;
            recipients(
                &mut env.recipient_session_ids,
                std::mem::take(&mut self.recipient_session_ids),
                false,
            )?;
            recipients(
                &mut env.recipient_instances,
                std::mem::take(&mut self.recipient_instances),
                true,
            )?;
            // The v1 format measures the normalized envelope with JSON HTML escaping.
            let encoded = encode(env)?;
            let extra = encoded
                .chars()
                .map(|ch| match ch {
                    '&' | '<' | '>' => 5,
                    '\u{2028}' | '\u{2029}' => 3,
                    _ => 0,
                })
                .sum::<usize>();
            if encoded.len() + extra > 65_536 {
                return Err(Error::Invalid);
            }
        }
        if let Some(f) = &self.task_fence
            && (f.task_id.is_empty()
                || f.claim_token.is_empty()
                || f.lease_version < 1
                || self
                    .envelope
                    .as_ref()
                    .is_none_or(|e| e.task_id != f.task_id))
        {
            return Err(Error::Invalid);
        }
        Ok(())
    }
}

#[derive(Serialize)]
struct Attempt {
    task_id: String,
    lease_version: i64,
    #[serde(skip)]
    token_hash: String,
}

impl PartialEq for Attempt {
    fn eq(&self, other: &Self) -> bool {
        use subtle::ConstantTimeEq;
        self.task_id == other.task_id
            && self.lease_version == other.lease_version
            && bool::from(
                self.token_hash
                    .as_bytes()
                    .ct_eq(other.token_hash.as_bytes()),
            )
    }
}

#[derive(Serialize)]
struct Message {
    id: String,
    context_id: String,
    session_id: String,
    dedupe_key: String,
    body: String,
    sequence: i64,
    created_at: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    envelope: Option<Envelope>,
    #[serde(skip_serializing_if = "Option::is_none")]
    agent_instance: Option<Instance>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    agent_instance_self_reported: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    task_attempt: Option<Attempt>,
}

const SELECT: &str = "SELECT id,context_id,session_id,dedupe_key,body,seq,created_at,envelope,
    instance_id,instance_label,attempt_task_id,attempt_version,attempt_token_hash FROM messages";

impl Message {
    fn read(row: Row) -> Result<Self> {
        let agent_instance = from_instance(row.text(8)?, row.text(9)?);
        let task_attempt = match row.optional(10)? {
            Some(task_id) => Some(Attempt {
                task_id,
                lease_version: row.num(11)?,
                token_hash: row.text(12)?,
            }),
            None => None,
        };
        Ok(Self {
            id: row.text(0)?,
            context_id: row.text(1)?,
            session_id: row.text(2)?,
            dedupe_key: row.text(3)?,
            body: row.text(4)?,
            sequence: row.num(5)?,
            created_at: row.text(6)?,
            envelope: row.optional(7)?.map(read_json).transpose()?,
            agent_instance_self_reported: agent_instance.is_some(),
            agent_instance,
            task_attempt,
        })
    }
}

pub(crate) async fn sequence(db: &mut Db, actor: &Actor, cid: &str) -> Result<Value> {
    require(db, actor, cid, READ).await?;
    let latest = db
        .one(
            "SELECT seq,created_at FROM messages WHERE context_id=$1 ORDER BY seq DESC LIMIT 1",
            &[cid],
        )
        .await?;
    match latest {
        Some(row) => Ok(json!({"sequence":row.num(0)?,"created_at":row.text(1)?})),
        None => Ok(json!({"sequence":0})),
    }
}

async fn tail(db: &mut Db, cid: &str) -> Result<i64> {
    db.one(
        "SELECT COALESCE(MAX(seq),0) FROM messages WHERE context_id=$1",
        &[cid],
    )
    .await?
    .ok_or(Error::Internal)?
    .num(0)
}

async fn insert(
    db: &mut Db,
    sid: &str,
    cid: &str,
    n: Note,
    attempt: Option<Attempt>,
) -> Result<Message> {
    let sequence = tail(db, cid).await?.checked_add(1).ok_or(Error::Internal)?;
    let id = id();
    let created_at = timestamp(db.now);
    let envelope = n
        .envelope
        .as_ref()
        .map(encode)
        .transpose()?
        .unwrap_or_default();
    let (iid, label) = instance_fields(n.agent_instance.as_ref());
    if !iid.is_empty() {
        crate::presence::update(db, sid, cid, iid, label, "").await?;
    }
    let (task, version, digest) = match &attempt {
        Some(a) => (
            a.task_id.as_str(),
            a.lease_version.to_string(),
            a.token_hash.as_str(),
        ),
        None => ("", String::new(), ""),
    };
    db.exec("INSERT INTO messages
        (id,context_id,session_id,dedupe_key,body,seq,created_at,envelope,instance_id,instance_label,
         attempt_task_id,attempt_version,attempt_token_hash)
        VALUES($1,$2,$3,$4,$5,CAST($6 AS BIGINT),ts($7),NULLIF($8,''),$9,$10,
            NULLIF($11,''),CAST(NULLIF($12,'') AS BIGINT),NULLIF($13,''))",
        &[&id,cid,sid,&n.dedupe_key,&n.body,&sequence.to_string(),&created_at,&envelope,iid,label,task,&version,digest]
    ).await?;
    Ok(Message {
        id,
        context_id: cid.to_owned(),
        session_id: sid.to_owned(),
        dedupe_key: n.dedupe_key,
        body: n.body,
        sequence,
        created_at,
        envelope: n.envelope,
        agent_instance_self_reported: n.agent_instance.is_some(),
        agent_instance: n.agent_instance,
        task_attempt: attempt,
    })
}

pub(super) async fn task_event(
    db: &mut Db,
    sid: &str,
    cid: &str,
    tid: &str,
    payload: Value,
    actor: Option<Instance>,
) -> Result<()> {
    let n = Note {
        dedupe_key: format!("task-event.{}", id()),
        agent_instance: actor,
        envelope: Some(Envelope::new(TASK_EVENT, tid.to_owned(), payload)),
        ..Default::default()
    };
    insert(db, sid, cid, n, None).await?;
    Ok(())
}

async fn valid_reference(db: &mut Db, cid: &str, mid: &str) -> Result<()> {
    if !mid.is_empty()
        && db
            .one(
                "SELECT id FROM messages WHERE context_id=$1 AND id=$2",
                &[cid, mid],
            )
            .await?
            .is_none()
    {
        return Err(Error::Invalid);
    }
    Ok(())
}

pub(super) async fn append(db: &mut Db, a: &Actor, q: Append) -> Result<Value> {
    let cid = &q.context_id;
    let mut n = q.message;
    // Check the caller-supplied shape before expanding routing shorthand.
    match require(db, a, cid, WRITE).await {
        Err(Error::Forbidden)
            if n.envelope.is_none()
                && n.agent_instance.is_none()
                && n.task_fence.is_none()
                && n.recipient_instances.is_empty() =>
        {
            require(db, a, cid, GUIDANCE).await?
        }
        result => result?,
    }
    n.normalize()?;
    let attempt = n.task_fence.as_ref().map(|f| Attempt {
        task_id: f.task_id.clone(),
        lease_version: f.lease_version,
        token_hash: hash(&f.claim_token),
    });
    if attempt.is_some() {
        require(db, a, cid, CLAIM).await?;
    }
    if let Some(env) = &n.envelope
        && (!env.task_id.is_empty()
            || !env.reply_to.is_empty()
            || !env.recipient_session_ids.is_empty()
            || env.schema == "comitia.request.v1")
    {
        require(db, a, cid, READ).await?;
    }
    let iid = instance_fields(n.agent_instance.as_ref()).0;
    let query = format!(
        "{SELECT} WHERE context_id=$1 AND session_id=$2 AND instance_id=$3 AND dedupe_key=$4"
    );
    if let Some(row) = db
        .one(AssertSqlSafe(query), &[cid, &a.sid, iid, &n.dedupe_key])
        .await?
    {
        let old = Message::read(row)?;
        if old.body != n.body
            || old.agent_instance != n.agent_instance
            || old.envelope != n.envelope
            || old.task_attempt != attempt
        {
            return Err(Error::Conflict);
        }
        return Ok(json!({"message":old}));
    }
    if let Some(f) = &n.task_fence {
        tasks::fence(db, &a.sid, cid, &f.task_id, f.lease_version, &f.claim_token).await?;
    }
    if let Some(env) = &n.envelope {
        valid_reference(db, cid, &env.reply_to).await?;
        if !env.task_id.is_empty()
            && db
                .one(
                    "SELECT id FROM tasks WHERE context_id=$1 AND id=$2",
                    &[cid, &env.task_id],
                )
                .await?
                .is_none()
        {
            return Err(Error::Invalid);
        }
        protocol::correlate(db, cid, &a.sid, env).await?;
        for sid in &env.recipient_session_ids {
            if !addressable(db, sid, cid, READ).await? {
                return Err(Error::Invalid);
            }
        }
    }
    Ok(json!({"message":insert(db,&a.sid,cid,n,attempt).await?}))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Get {
    context_id: String,
    message_id: String,
}

pub(super) async fn get(db: &mut Db, a: &Actor, q: Get) -> Result<Value> {
    require(db, a, &q.context_id, READ).await?;
    let row = db
        .one(
            AssertSqlSafe(format!("{SELECT} WHERE context_id=$1 AND id=$2")),
            &[&q.context_id, &q.message_id],
        )
        .await?
        .ok_or(Error::Forbidden)?;
    Ok(json!({"message":Message::read(row)?}))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Cursor {
    context_id: String,
    #[serde(default)]
    agent_instance: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Ack {
    context_id: String,
    #[serde(default)]
    agent_instance: String,
    after: i64,
}

async fn position(db: &mut Db, sid: &str, cid: &str, iid: &str) -> Result<i64> {
    if !iid.is_empty() && !valid_id(iid) {
        return Err(Error::Invalid);
    }
    db.one(
        "SELECT seq FROM acks WHERE session_id=$1 AND context_id=$2 AND instance_id=$3",
        &[sid, cid, iid],
    )
    .await?
    .map_or(Ok(0), |row| row.num(0))
}

pub(super) async fn cursor(db: &mut Db, a: &Actor, q: Cursor) -> Result<Value> {
    require(db, a, &q.context_id, READ).await?;
    Ok(json!({"cursor":position(db,&a.sid,&q.context_id,&q.agent_instance).await?}))
}

pub(super) async fn ack(db: &mut Db, a: &Actor, q: Ack) -> Result<Value> {
    require(db, a, &q.context_id, READ).await?;
    if q.after < 0
        || q.after > tail(db, &q.context_id).await?
        || (!q.agent_instance.is_empty() && !valid_id(&q.agent_instance))
    {
        return Err(Error::Invalid);
    }
    db.exec("INSERT INTO acks (session_id,context_id,instance_id,seq,updated_at)
             VALUES ($1,$2,$3,CAST($4 AS BIGINT),ts($5))
             ON CONFLICT (session_id,context_id,instance_id)
             DO UPDATE SET seq=excluded.seq,updated_at=excluded.updated_at WHERE acks.seq < excluded.seq",
             &[&a.sid,&q.context_id,&q.agent_instance,&q.after.to_string(),&timestamp(db.now)]).await?;
    Ok(json!({}))
}

#[derive(Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub(super) struct Replay {
    context_id: String,
    after: i64,
    #[serde(default = "default_limit")]
    limit: usize,
    max_bytes: usize,
    page: bool,
    from_cursor: bool,
    agent_instance: String,
    for_instance: String,
    from_instance: String,
    from_session: String,
    strict_recipients: bool,
    exclude_self: bool,
    task_id: String,
    reply_to: String,
    thread_id: String,
    schema: String,
    schemas: Vec<String>,
}

impl Replay {
    fn validate(&self) -> Result<()> {
        if self.after < 0
            || self.max_bytes > 4 << 20
            || !(1..=1000).contains(&self.limit)
            || (self.from_cursor && self.after != 0)
            || (self.strict_recipients && self.for_instance.is_empty())
            || self.schemas.len() > 64
            || self.schemas.iter().any(|s| s.len() > 128)
            || [
                &self.agent_instance,
                &self.from_instance,
                &self.for_instance,
            ]
            .iter()
            .any(|id| !id.is_empty() && !valid_id(id))
        {
            return Err(Error::Invalid);
        }
        Ok(())
    }

    async fn batch(&self, db: &mut Db, through: i64) -> Result<Vec<Row>> {
        let start = through.to_string();
        let mut args = vec![self.context_id.as_str(), start.as_str()];
        let mut query = format!("{SELECT} WHERE context_id=$1 AND seq>CAST($2 AS BIGINT)");
        if !self.thread_id.is_empty() {
            // Resolve the complete thread before applying the replay cursor.
            // UNION terminates even on a cyclic graph in imported data.
            let reply = if db.is_postgres() {
                "CAST(envelope AS json)->>'reply_to'"
            } else {
                "json_extract(envelope,'$.reply_to')"
            };
            query.push_str(&format!(
                " AND id IN (
                WITH RECURSIVE links AS MATERIALIZED (
                    SELECT id, {reply} AS parent FROM messages WHERE context_id=$1
                ), thread(id) AS (
                    SELECT id FROM links WHERE id=$3
                    UNION SELECT links.id FROM links JOIN thread ON links.parent=thread.id
                ) SELECT id FROM thread)"
            ));
            args.push(&self.thread_id);
        }
        // Filter authors before transferring message bodies from the database.
        for (column, value) in [
            ("session_id", &self.from_session),
            ("instance_id", &self.from_instance),
        ] {
            if !value.is_empty() {
                args.push(value);
                query.push_str(&format!(" AND {column}=${}", args.len()));
            }
        }
        query.push_str(" ORDER BY seq LIMIT 8");
        db.rows(AssertSqlSafe(query), &args).await
    }

    fn matches(&self, sid: &str, m: &Message) -> bool {
        let author = instance_fields(m.agent_instance.as_ref()).0;
        if self.exclude_self && m.session_id == sid && author == self.agent_instance {
            return false;
        }
        let schema = m.envelope.as_ref().map_or("", |e| e.schema.as_str());
        if (!self.schema.is_empty() && self.schema != schema)
            || (!self.schemas.is_empty() && !self.schemas.iter().any(|s| s == schema))
        {
            return false;
        }
        let Some(e) = &m.envelope else {
            return self.task_id.is_empty() && self.reply_to.is_empty();
        };
        if (!self.task_id.is_empty() && e.task_id != self.task_id)
            || (!self.reply_to.is_empty() && e.reply_to != self.reply_to)
            || (schema == TASK_EVENT
                && e.payload["kind"] == "renewed"
                && self.schema.is_empty()
                && self.schemas.is_empty())
        {
            return false;
        }
        if self.for_instance.is_empty() {
            return true;
        }
        if !e.recipient_instances.is_empty() {
            if !e.recipient_instances.contains(&self.for_instance) {
                return false;
            }
            if !self.strict_recipients {
                return true;
            }
        }
        e.recipient_session_ids.is_empty() || e.recipient_session_ids.iter().any(|s| s == sid)
    }
}

pub(super) async fn replay(db: &mut Db, a: &Actor, q: Replay) -> Result<Value> {
    q.validate()?;
    require(db, a, &q.context_id, READ).await?;
    valid_reference(db, &q.context_id, &q.reply_to).await?;
    valid_reference(db, &q.context_id, &q.thread_id).await?;
    let mut through = if q.from_cursor {
        position(db, &a.sid, &q.context_id, &q.agent_instance).await?
    } else {
        q.after
    };
    let mut next = through;
    let mut messages = vec![];
    let mut bytes = 2;
    let budget = if q.max_bytes == 0 {
        BODY_LIMIT
    } else {
        q.max_bytes
    };
    // Fetch bounded batches, preserving a high-water mark through nonmatches.
    // The first complete message is always returned, even above the soft cap.
    let more = 'scan: loop {
        let rows = q.batch(db, through).await?;
        let done = rows.len() < 8;
        for row in rows {
            let item = Message::read(row)?;
            if q.matches(&a.sid, &item) {
                bytes += encode(&item)?.len() + usize::from(!messages.is_empty());
                if messages.len() == q.limit || (!messages.is_empty() && bytes > budget) {
                    break 'scan true;
                }
                next = item.sequence;
                messages.push(item);
                through = next;
            } else {
                through = item.sequence;
            }
        }
        if done {
            through = through.max(tail(db, &q.context_id).await?);
            break false;
        }
    };
    if q.page {
        Ok(
            json!({"page":{"messages":messages,"next_after":next,"scanned_through":through,"has_more":more}}),
        )
    } else {
        Ok(json!({"messages":messages}))
    }
}

// The conformance corpus checks these descriptors against the supported legacy
// server. They describe the built-ins without accepting client registrations.
static BUILTINS: std::sync::LazyLock<Vec<Value>> = std::sync::LazyLock::new(|| {
    serde_json::from_str(include_str!("../../builtins.json")).expect("checked message descriptors")
});

pub(super) fn discover(route: &str, body: Value) -> Result<Value> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Lookup {
        schema: String,
    }

    if route == "messages/schemas/list" {
        if body != json!({}) {
            return Err(Error::Invalid);
        }
        return Ok(json!({"message_schemas": *BUILTINS}));
    }
    let Lookup { schema } = decode(body)?;
    let descriptor = BUILTINS
        .iter()
        .find(|m| m["id"] == schema)
        .ok_or(Error::NotFound)?;
    Ok(json!({"message_schema": descriptor}))
}

pub(crate) fn validate_record(message: &Value) -> Result<()> {
    let envelope: Envelope = decode(message["envelope"].clone())?;
    if !envelope.extensions.is_empty() {
        return Err(Error::Invalid);
    }
    protocol::validate(&envelope, message["body"].as_str().unwrap_or_default())
}
