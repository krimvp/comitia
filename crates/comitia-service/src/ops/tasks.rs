use super::*;
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use chrono::Duration;
use comitia_storage::AssertSqlSafe;
use subtle::ConstantTimeEq;

const SELECT: &str = "SELECT id,context_id,title,body,status,lease_owner_session_id,lease_instance,lease_label,
    lease_version,lease_expires_at,lease_token_hash,created_at,updated_at,outcome_reason FROM tasks";

// The aliases also accept compact receipts imported from the legacy store.
#[derive(Serialize, Deserialize)]
struct Task {
    #[serde(alias = "ID")]
    id: String,
    #[serde(alias = "ContextID")]
    context_id: String,
    #[serde(alias = "Title")]
    title: String,
    #[serde(alias = "Body")]
    body: String,
    #[serde(alias = "Status")]
    status: String,
    #[serde(alias = "LeaseOwnerSessionID")]
    lease_owner_session_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    lease_owner_instance: Option<Instance>,
    #[serde(alias = "LeaseVersion")]
    lease_version: i64,
    #[serde(alias = "LeaseExpiresAt")]
    lease_expires_at: Option<String>,
    #[serde(skip)]
    lease_token_hash: String,
    #[serde(alias = "CreatedAt")]
    created_at: String,
    #[serde(alias = "UpdatedAt")]
    updated_at: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    outcome_reason: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    lease_expired: bool,
}

impl Task {
    fn read(row: Row) -> Result<Self> {
        Ok(Self {
            id: row.text(0)?,
            context_id: row.text(1)?,
            title: row.text(2)?,
            body: row.text(3)?,
            status: row.text(4)?,
            lease_owner_session_id: row.optional(5)?.unwrap_or_default(),
            lease_owner_instance: from_instance(row.text(6)?, row.text(7)?),
            lease_version: row.num(8)?,
            lease_expires_at: row.optional(9)?,
            lease_token_hash: row.text(10)?,
            created_at: row.text(11)?,
            updated_at: row.text(12)?,
            outcome_reason: row.text(13)?,
            lease_expired: false,
        })
    }

    fn unexpired(&self, db: &Db) -> Result<bool> {
        Ok(self.status == "leased"
            && self
                .lease_expires_at
                .as_deref()
                .map(parse_time)
                .transpose()?
                .is_some_and(|t| t > db.now))
    }

    async fn live(&self, db: &mut Db) -> Result<bool> {
        Ok(self.unexpired(db)?
            && addressable(db, &self.lease_owner_session_id, &self.context_id, CLAIM).await?)
    }

    fn holder(&self, sid: &str, raw: &str) -> bool {
        !raw.is_empty()
            && self.lease_owner_session_id == sid
            && bool::from(self.lease_token_hash.as_bytes().ct_eq(hash(raw).as_bytes()))
    }

    async fn event(
        &self,
        db: &mut Db,
        sid: &str,
        kind: &str,
        previous: &str,
        author: Option<Instance>,
    ) -> Result<()> {
        let mut event =
            json!({"kind":kind,"status":self.status,"lease_version":self.lease_version});
        if !previous.is_empty() {
            event["previous_status"] = json!(previous);
        }
        if !self.lease_owner_session_id.is_empty() {
            event["lease_owner_session_id"] = json!(self.lease_owner_session_id);
        }
        if let Some(i) = &self.lease_owner_instance {
            event["lease_owner_instance"] = json!(i);
        }
        if !self.outcome_reason.is_empty() {
            event["reason"] = json!(self.outcome_reason);
        }
        messages::task_event(db, sid, &self.context_id, &self.id, event, author).await
    }

    async fn save(&self, db: &mut Db) -> Result<()> {
        let (iid, label) = instance_fields(self.lease_owner_instance.as_ref());
        // A terminal task retains owner attribution but never a live fence.
        let expiry = self.lease_expires_at.as_deref().unwrap_or(&self.updated_at);
        db.exec(
            "UPDATE tasks SET status=$1, lease_owner_session_id=NULLIF($2,''),
            lease_instance=$3,lease_label=$4,lease_version=CAST($5 AS BIGINT),
            lease_expires_at=CASE WHEN $1='leased' THEN ts($6) ELSE NULL END,
            lease_token_hash=$7,updated_at=ts($8),outcome_reason=$9 WHERE id=$10",
            &[
                &self.status,
                &self.lease_owner_session_id,
                iid,
                label,
                &self.lease_version.to_string(),
                expiry,
                &self.lease_token_hash,
                &self.updated_at,
                &self.outcome_reason,
                &self.id,
            ],
        )
        .await?;
        Ok(())
    }

    async fn holder_result(
        mut self,
        db: &mut Db,
        a: &Actor,
        secret: Option<String>,
    ) -> Result<Value> {
        match require(db, a, &self.context_id, READ).await {
            Err(Error::Forbidden) => {
                self.title.clear();
                self.body.clear();
            }
            result => result?,
        }
        Ok(match secret {
            Some(token) => json!({"claim":{"task":self,"token":token}}),
            None => json!({"task":self}),
        })
    }
}

async fn load(db: &mut Db, id: &str) -> Result<Task> {
    let row = db
        .one(AssertSqlSafe(format!("{SELECT} WHERE id=$1")), &[id])
        .await?
        .ok_or(Error::Forbidden)?;
    Task::read(row)
}

pub(super) async fn fence(
    db: &mut Db,
    sid: &str,
    cid: &str,
    tid: &str,
    version: i64,
    raw: &str,
) -> Result<()> {
    let task = load(db, tid).await?;
    if task.context_id != cid {
        return Err(Error::Forbidden);
    }
    if !task.unexpired(db)? || task.lease_version != version || !task.holder(sid, raw) {
        return Err(Error::StaleClaim);
    }
    Ok(())
}

// The v1 format uses HTML-safe escaping when hashing operation tuples.
fn fingerprint(parts: Value) -> String {
    hash(
        &parts
            .to_string()
            .replace('&', "\\u0026")
            .replace('<', "\\u003c")
            .replace('>', "\\u003e")
            .replace('\u{2028}', "\\u2028")
            .replace('\u{2029}', "\\u2029"),
    )
}

async fn receipt(db: &mut Db, sid: &str, op: &str, fingerprint: &str) -> Result<Option<Task>> {
    if op.is_empty() {
        return Ok(None);
    }
    if op.len() > 256 {
        return Err(Error::Invalid);
    }
    let Some(row)=db.one("SELECT fingerprint,result FROM task_mutation_receipts WHERE session_id=$1 AND operation_id=$2",&[sid,op]).await?
        else{return Ok(None);};
    if row.text(0)? != fingerprint {
        return Err(Error::Conflict);
    }
    let mut result: Task = read_json(row.text(1)?)?;
    let task = load(db, &result.id).await?;
    if task.context_id != result.context_id {
        return Err(Error::Internal);
    }
    result.title = task.title;
    result.body = task.body;
    Ok(Some(result))
}

async fn record(db: &mut Db, sid: &str, op: &str, fingerprint: &str, t: &Task) -> Result<()> {
    if !op.is_empty() {
        let mut compact = json!(t);
        compact["title"] = json!("");
        compact["body"] = json!("");
        db.exec("INSERT INTO task_mutation_receipts(session_id,operation_id,fingerprint,result) VALUES($1,$2,$3,$4)",
            &[sid,op,fingerprint,&compact.to_string()]).await?;
    }
    Ok(())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Create {
    context_id: String,
    task: NewTask,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NewTask {
    title: String,
    #[serde(default)]
    body: String,
    #[serde(default)]
    operation_id: String,
}

pub(super) async fn create(db: &mut Db, a: &Actor, q: Create) -> Result<Value> {
    let cid = &q.context_id;
    let NewTask {
        title,
        body,
        operation_id,
    } = q.task;
    if title.is_empty() || title.len() > 4096 || body.len() > BODY_LIMIT {
        return Err(Error::Invalid);
    }
    require(db, a, cid, WRITE).await?;
    let digest = fingerprint(json!(["create", cid, title, body]));
    if let Some(t) = receipt(db, &a.sid, &operation_id, &digest).await? {
        if t.context_id != *cid {
            return Err(Error::Conflict);
        }
        return Ok(json!({"task":t}));
    }
    let tid = id();
    db.exec(
        "INSERT INTO tasks (id,context_id,title,body,status,created_at,updated_at)
             VALUES ($1,$2,$3,$4,'pending',ts($5),ts($5))",
        &[&tid, cid, &title, &body, &timestamp(db.now)],
    )
    .await?;
    let task = load(db, &tid).await?;
    task.event(db, &a.sid, "created", "", None).await?;
    record(db, &a.sid, &operation_id, &digest, &task).await?;
    Ok(json!({"task":task}))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Get {
    task_id: String,
}

pub(super) async fn get(db: &mut Db, a: &Actor, q: Get) -> Result<Value> {
    let mut task = load(db, &q.task_id).await?;
    require(db, a, &task.context_id, READ).await?;
    task.lease_expired = task.status == "leased" && !task.live(db).await?;
    Ok(json!({"task":task}))
}

#[derive(Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub(super) struct List {
    context_id: String,
    status: String,
    claimable: bool,
    owner_session: String,
    owner_instance: String,
    mine: bool,
    page: bool,
    after_id: String,
    #[serde(default = "default_limit")]
    limit: usize,
}

#[derive(Deserialize, Serialize)]
struct PageCursor {
    created_at: String,
    id: String,
}

impl PageCursor {
    // Rust storage uses fixed-width UTC timestamps for SQLite ordering.
    // The legacy cursor format instead removes trailing fractional zeroes.
    fn encoded(&self) -> Result<String> {
        let wire = match self.created_at.strip_suffix('Z') {
            Some(t) if t.contains('.') => {
                format!("{}Z", t.trim_end_matches('0').trim_end_matches('.'))
            }
            _ => self.created_at.clone(),
        };
        Ok(URL_SAFE_NO_PAD.encode(encode(&Self {
            created_at: wire,
            id: self.id.clone(),
        })?))
    }
}

impl List {
    fn matches(&self, t: &Task) -> bool {
        if self.claimable && t.status != "pending" && !t.lease_expired {
            return false;
        }
        if self.owner_session.is_empty() && self.owner_instance.is_empty() {
            return true;
        }
        t.status == "leased"
            && !t.lease_expired
            && (self.owner_session.is_empty() || self.owner_session == t.lease_owner_session_id)
            && (self.owner_instance.is_empty()
                || self.owner_instance == instance_fields(t.lease_owner_instance.as_ref()).0)
    }
}

pub(super) async fn list(db: &mut Db, a: &Actor, mut q: List) -> Result<Value> {
    if !(1..=1000).contains(&q.limit)
        || (q.mine && !q.owner_session.is_empty())
        || q.owner_session.len() > 128
        || (!q.owner_instance.is_empty() && !valid_id(&q.owner_instance))
        || q.after_id.len() > 684
        || !matches!(
            q.status.as_str(),
            "" | "pending" | "leased" | "completed" | "failed" | "cancelled"
        )
    {
        return Err(Error::Invalid);
    }
    require(db, a, &q.context_id, READ).await?;
    if q.mine {
        q.owner_session = a.sid.clone();
    }
    let paged = q.page || !q.after_id.is_empty();
    let mut cursor = if q.after_id.is_empty() {
        PageCursor {
            created_at: "0001-01-01T00:00:00Z".into(),
            id: String::new(),
        }
    } else {
        let raw = URL_SAFE_NO_PAD
            .decode(&q.after_id)
            .map_err(|_| Error::Invalid)?;
        let c: PageCursor = serde_json::from_slice(&raw).map_err(|_| Error::Invalid)?;
        if c.id.is_empty() || c.id.len() > 128 {
            return Err(Error::Invalid);
        }
        PageCursor {
            created_at: timestamp(parse_time(&c.created_at).map_err(|_| Error::Invalid)?),
            id: c.id,
        }
    };
    let query = format!(
        "{SELECT} WHERE context_id=$1 AND ($2='' OR status=$2)
        AND (created_at,id)>(ts($3),$4) ORDER BY created_at,id LIMIT 8"
    );
    let mut tasks = vec![];
    let mut next = q.after_id.clone();
    let mut bytes = 2;
    let more = 'page: loop {
        let rows = db
            .rows(
                AssertSqlSafe(query.as_str()),
                &[&q.context_id, &q.status, &cursor.created_at, &cursor.id],
            )
            .await?;
        let done = rows.len() < 8;
        for row in rows {
            let mut task = Task::read(row)?;
            cursor = PageCursor {
                created_at: task.created_at.clone(),
                id: task.id.clone(),
            };
            task.lease_expired = task.status == "leased" && !task.live(db).await?;
            if !q.matches(&task) {
                continue;
            }
            if tasks.len() == q.limit {
                break 'page true;
            }
            bytes += encode(&task)?.len() + 1;
            if bytes > 8 << 20 && !tasks.is_empty() {
                if !paged {
                    return Err(Error::Invalid);
                }
                break 'page true;
            }
            next = cursor.encoded()?;
            tasks.push(task);
        }
        if done {
            break false;
        }
    };
    if paged {
        Ok(json!({"task_page":{"tasks":tasks,"next_after":next,"has_more":more}}))
    } else {
        Ok(json!({"tasks":tasks}))
    }
}

#[derive(Deserialize)]
struct Change {
    task_id: String,
    #[serde(default)]
    operation_id: String,
    #[serde(default)]
    claim_token: String,
    lease_version: Option<i64>,
    claim_instance: Option<Instance>,
    lease_seconds: Option<f64>,
    ttl: Option<i64>,
    #[serde(default)]
    open_ended: bool,
    #[serde(default)]
    reason: String,
}

impl Change {
    fn parse(route: &str, body: Value) -> Result<Self> {
        // Share the transition implementation without accepting another
        // operation's fields (not even a normally harmless default).
        for key in body.as_object().ok_or(Error::Invalid)?.keys() {
            let valid = match key.as_str() {
                "task_id" => true,
                "lease_version" => route != "tasks/claim",
                "claim_instance" => matches!(route, "tasks/claim" | "tasks/recover"),
                "claim_token" => !matches!(route, "tasks/claim" | "tasks/recover"),
                "lease_seconds" | "ttl" | "open_ended" => {
                    matches!(route, "tasks/claim" | "tasks/renew")
                }
                "reason" => matches!(route, "tasks/fail" | "tasks/cancel"),
                "operation_id" => matches!(
                    route,
                    "tasks/claim" | "tasks/renew" | "tasks/fail" | "tasks/cancel"
                ),
                _ => false,
            };
            if !valid {
                return Err(Error::Invalid);
            }
        }
        let q: Self = decode(body)?;
        validate_instance(q.claim_instance.as_ref())?;
        if q.task_id.is_empty()
            || q.operation_id.len() > 256
            || (route != "tasks/claim" && q.lease_version.is_none())
            || (route == "tasks/recover" && q.lease_version.unwrap_or(0) < 1)
            || (matches!(route, "tasks/fail" | "tasks/cancel")
                && (q.reason.trim().is_empty()
                    || q.reason.len() > 4096
                    || q.lease_version.unwrap_or(-1) < 0))
        {
            return Err(Error::Invalid);
        }
        Ok(q)
    }

    fn duration_ns(&self) -> Result<i64> {
        let ns = match (self.open_ended, self.lease_seconds, self.ttl) {
            (true, None, None) => return Ok(i64::MAX),
            (false, None, None) => 300_000_000_000,
            (false, Some(s), None) => (s * 1e9) as i64,
            (false, None, Some(ns)) => ns,
            _ => return Err(Error::Invalid),
        };
        if !(1_000_000_000..=86_400_000_000_000).contains(&ns) {
            return Err(Error::Invalid);
        }
        Ok(ns)
    }

    fn digest(&self, route: &str, duration: i64) -> String {
        let version = self.lease_version;
        let digest = hash(&self.claim_token);
        fingerprint(match route {
            "tasks/claim" => json!(["claim", self.task_id, duration, self.claim_instance]),
            "tasks/renew" => json!(["renew", self.task_id, digest, version, duration]),
            "tasks/fail" => json!(["failed", self.task_id, digest, version, self.reason]),
            "tasks/cancel" => json!(["cancelled", self.task_id, digest, version, self.reason]),
            _ => Value::Null,
        })
    }
}

async fn permitted(db: &mut Db, a: &Actor, cid: &str, bit: i64) -> Result<bool> {
    match require(db, a, cid, bit).await {
        Ok(()) => Ok(true),
        Err(Error::Forbidden) => Ok(false),
        Err(e) => Err(e),
    }
}

// Replaying a receipt or explicitly recovering an active lease rotates
// only its secret. No new expiry, public event, version or receipt is issued.
async fn rotate(db: &mut Db, t: Task, a: &Actor) -> Result<Value> {
    let raw = token();
    db.exec(
        "UPDATE tasks SET lease_token_hash=$1 WHERE id=$2",
        &[&hash(&raw), &t.id],
    )
    .await?;
    t.holder_result(db, a, Some(raw)).await
}

pub(super) async fn transition(db: &mut Db, a: &Actor, route: &str, body: Value) -> Result<Value> {
    let q = Change::parse(route, body)?;
    let mut t = load(db, &q.task_id).await?;
    let cid = &t.context_id;
    let version = q.lease_version.unwrap_or_default();
    let admin =
        matches!(route, "tasks/cancel" | "tasks/release") && permitted(db, a, cid, ADMIN).await?;
    if !admin {
        require(db, a, cid, CLAIM).await?;
    }
    if route == "tasks/recover" {
        require(db, a, cid, READ).await?;
        if !t.unexpired(db)?
            || t.lease_owner_session_id != a.sid
            || t.lease_version != version
            || (t.lease_owner_instance.is_some()
                && instance_fields(t.lease_owner_instance.as_ref()).0
                    != instance_fields(q.claim_instance.as_ref()).0)
        {
            return Err(Error::StaleClaim);
        }
        return rotate(db, t, a).await;
    }

    let duration = q.duration_ns()?;
    let digest = q.digest(route, duration);
    if let Some(recorded) = receipt(db, &a.sid, &q.operation_id, &digest).await? {
        if recorded.id != t.id || recorded.context_id != t.context_id {
            return Err(Error::Conflict);
        }
        if matches!(route, "tasks/fail" | "tasks/cancel") {
            return recorded.holder_result(db, a, None).await;
        }
        if !t.unexpired(db)?
            || t.lease_owner_session_id != a.sid
            || t.lease_version != recorded.lease_version
            || recorded.status != "leased"
            || recorded.lease_owner_session_id != a.sid
        {
            return Err(Error::Conflict);
        }
        return rotate(db, recorded, a).await;
    }

    let previous = t.status.clone();
    let holder = t.holder(&a.sid, &q.claim_token);
    let mut author = if t.lease_owner_session_id == a.sid {
        t.lease_owner_instance.clone()
    } else {
        None
    };
    let mut secret = None;
    let kind = match route {
        "tasks/claim" | "tasks/renew" => {
            let claim = route == "tasks/claim";
            if claim {
                if !matches!(t.status.as_str(), "pending" | "leased") || t.live(db).await? {
                    return Err(Error::Conflict);
                }
                t.status = "leased".into();
                t.lease_owner_session_id = a.sid.clone();
                t.lease_owner_instance = q.claim_instance;
                author = t.lease_owner_instance.clone();
            } else if !holder || t.lease_version != version || !t.unexpired(db)? {
                return Err(Error::StaleClaim);
            }
            t.lease_version = t.lease_version.checked_add(1).ok_or(Error::Internal)?;
            let expiry = if duration == i64::MAX {
                a.expires
            } else {
                a.expires
                    .min(db.now + Duration::microseconds(duration / 1000))
            };
            t.lease_expires_at = Some(timestamp(expiry));
            let raw = token();
            t.lease_token_hash = hash(&raw);
            secret = Some(raw);
            if claim { "claimed" } else { "renewed" }
        }
        "tasks/release" => {
            if !holder && !admin {
                return Err(Error::Forbidden);
            }
            if t.status != "leased" {
                return Err(Error::Conflict);
            }
            if t.lease_version != version {
                return Err(Error::StaleClaim);
            }
            t.status = "pending".into();
            t.lease_version = t.lease_version.checked_add(1).ok_or(Error::Internal)?;
            t.lease_owner_session_id.clear();
            t.lease_owner_instance = None;
            t.lease_token_hash.clear();
            t.lease_expires_at = None;
            "released"
        }
        "tasks/fail" | "tasks/cancel" | "tasks/complete" => {
            if route != "tasks/complete" && !matches!(t.status.as_str(), "pending" | "leased") {
                return Err(Error::Conflict);
            }
            if t.lease_version != version || (!admin && (!holder || !t.unexpired(db)?)) {
                return Err(Error::StaleClaim);
            }
            let status = match route {
                "tasks/fail" => "failed",
                "tasks/cancel" => "cancelled",
                _ => "completed",
            };
            t.status = status.into();
            t.outcome_reason = q.reason;
            t.lease_token_hash.clear();
            t.lease_expires_at = None;
            status
        }
        _ => return Err(Error::NotFound),
    };
    t.updated_at = timestamp(db.now);
    t.save(db).await?;
    t.event(db, &a.sid, kind, &previous, author).await?;
    record(db, &a.sid, &q.operation_id, &digest, &t).await?;
    t.holder_result(db, a, secret).await
}
